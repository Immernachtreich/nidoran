//! SSH tunnels: a local port whose connections are forwarded over SSH (optionally
//! through a bastion / jump host) to the database server.

use std::{path::PathBuf, sync::Arc};

use russh::{
    client::{self, Handle},
    keys::{agent::AgentIdentity, key::PrivateKeyWithHashAlg},
};
use tokio::net::TcpListener;

use crate::db::{SshAuth, SshConfig};

/// A running tunnel. Dropping it stops forwarding and closes the SSH session.
pub struct Tunnel {
    /// Local port (on 127.0.0.1) that leads to the database.
    pub port: u16,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Checks the server's host key against `~/.ssh/known_hosts`.
struct Client {
    host: String,
    port: u16,
}

impl client::Handler for Client {
    type Error = russh::Error;

    // A key that differs from the known one is refused. An unknown host is accepted
    // (and not recorded), like a first connection that the user confirmed.
    // shortcut: no prompt for unknown hosts; add one if the app gets a trust dialog.
    async fn check_server_key(&mut self, key: &russh::keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let russh::keys::PublicKeyOrCertificate::PublicKey { key, .. } = key else { return Ok(true) };
        match russh::keys::check_known_hosts(&self.host, self.port, key) {
            Err(russh::keys::Error::KeyChanged { line }) => {
                Err(russh::Error::Keys(russh::keys::Error::KeyChanged { line }))
            }
            _ => Ok(true),
        }
    }
}

fn err(e: impl std::fmt::Display) -> String {
    format!("SSH: {e}")
}

/// "host" or "host:port", default port 22.
fn host_port(s: &str) -> Result<(String, u16), String> {
    let s = s.trim();
    match s.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => {
            Ok((host.to_string(), port.parse().map_err(|_| format!("Invalid SSH port \"{port}\""))?))
        }
        _ => Ok((s.to_string(), 22)),
    }
}

/// `~/x` → `$HOME/x`.
fn expand_home(path: &str) -> PathBuf {
    match (path.trim().strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(path.trim()),
    }
}

/// Open a tunnel to `target_host:target_port` as seen from the SSH server.
pub async fn open(ssh: &SshConfig, target_host: &str, target_port: u16) -> Result<Tunnel, String> {
    if ssh.host.trim().is_empty() {
        return Err("SSH host is required".into());
    }
    let port: u16 = ssh.port.trim().parse().map_err(|_| format!("Invalid SSH port \"{}\"", ssh.port))?;
    let config = Arc::new(client::Config { nodelay: true, ..Default::default() });

    // Through a bastion: SSH to it, then run the real SSH session over a forwarded channel.
    // shortcut: the bastion uses the same login and authentication as the SSH host.
    let (bastion, session) = if ssh.bastion.trim().is_empty() {
        let addr = crate::net::fastest_addr(ssh.host.trim(), port).await.map_err(err)?;
        let mut session = client::connect(config, addr, Client { host: ssh.host.trim().into(), port })
            .await
            .map_err(err)?;
        authenticate(&mut session, ssh).await?;
        (None, session)
    } else {
        let (jump_host, jump_port) = host_port(&ssh.bastion)?;
        let jump_addr = crate::net::fastest_addr(&jump_host, jump_port)
            .await
            .map_err(|e| format!("SSH bastion: {e}"))?;
        let mut jump = client::connect(config.clone(), jump_addr, Client { host: jump_host.clone(), port: jump_port })
            .await
            .map_err(|e| format!("SSH bastion: {e}"))?;
        authenticate(&mut jump, ssh).await.map_err(|e| format!("Bastion {e}"))?;
        let channel = jump
            .channel_open_direct_tcpip(ssh.host.trim(), port as u32, "127.0.0.1", 0)
            .await
            .map_err(|e| format!("SSH bastion could not reach {}:{port}: {e}", ssh.host.trim()))?;
        let mut session = client::connect_stream(config, channel.into_stream(), Client { host: ssh.host.trim().into(), port })
            .await
            .map_err(err)?;
        authenticate(&mut session, ssh).await?;
        (Some(jump), session)
    };

    let listener = TcpListener::bind(("127.0.0.1", 0)).await.map_err(err)?;
    let local_port = listener.local_addr().map_err(err)?.port();
    let session = Arc::new(session);
    let target_host = target_host.to_string();
    let task = tokio::spawn(async move {
        // Kept alive for as long as the tunnel runs.
        let _bastion = bastion;
        while let Ok((mut socket, peer)) = listener.accept().await {
            let session = session.clone();
            let target_host = target_host.clone();
            tokio::spawn(async move {
                let channel = session
                    .channel_open_direct_tcpip(target_host, target_port as u32, peer.ip().to_string(), peer.port() as u32)
                    .await;
                if let Ok(channel) = channel {
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut socket, &mut stream).await;
                }
            });
        }
    });
    Ok(Tunnel { port: local_port, task })
}

async fn authenticate<H: client::Handler>(session: &mut Handle<H>, ssh: &SshConfig) -> Result<(), String> {
    let user = ssh.user.trim();
    if user.is_empty() {
        return Err("SSH login is required".into());
    }
    let ok = match ssh.auth {
        SshAuth::Password => session.authenticate_password(user, &ssh.password).await.map_err(err)?.success(),
        SshAuth::Key => {
            if ssh.key_file.trim().is_empty() {
                return Err("SSH private key file is required".into());
            }
            let passphrase = Some(ssh.passphrase.as_str()).filter(|p| !p.is_empty());
            let key = russh::keys::load_secret_key(expand_home(&ssh.key_file), passphrase)
                .map_err(|e| format!("SSH key {}: {e}", ssh.key_file.trim()))?;
            let hash = session.best_supported_rsa_hash().await.map_err(err)?.flatten();
            session
                .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await
                .map_err(err)?
                .success()
        }
        SshAuth::Agent => agent_auth(session, user).await?,
    };
    if ok {
        Ok(())
    } else {
        Err(format!("SSH authentication failed for \"{user}\""))
    }
}

#[cfg(unix)]
async fn agent_auth<H: client::Handler>(session: &mut Handle<H>, user: &str) -> Result<bool, String> {
    let mut agent = russh::keys::agent::client::AgentClient::connect_env()
        .await
        .map_err(|e| format!("SSH agent not available (is SSH_AUTH_SOCK set?): {e}"))?;
    let identities = agent.request_identities().await.map_err(err)?;
    let hash = session.best_supported_rsa_hash().await.map_err(err)?.flatten();
    for id in identities {
        if let AgentIdentity::PublicKey { key, .. } = id {
            let result = session.authenticate_publickey_with(user, key, hash, &mut agent).await;
            if result.is_ok_and(|r| r.success()) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[cfg(not(unix))]
async fn agent_auth<H: client::Handler>(_: &mut Handle<H>, _: &str) -> Result<bool, String> {
    Err("SSH agent authentication is only supported on Linux and macOS".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bastion_addresses() {
        assert_eq!(host_port("jump.example.com").unwrap(), ("jump.example.com".into(), 22));
        assert_eq!(host_port(" jump:2222 ").unwrap(), ("jump".into(), 2222));
        assert!(host_port("jump:x").is_err());
    }
}
