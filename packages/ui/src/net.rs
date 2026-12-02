//! Picking a reachable address for a host name ("Happy Eyeballs", RFC 8305).
//!
//! sqlx and russh connect through tokio, which tries a name's addresses one after another
//! and waits out each. On mobile data (IPv6, often IPv6-only with NAT64) a server whose
//! AAAA record leads nowhere makes the first attempt hang until our connect timeout, so the
//! working IPv4 address is never tried. On most Wi-Fi there is no IPv6 route, the attempt
//! fails at once and the problem doesn't show.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use futures_util::stream::{FuturesUnordered, StreamExt};
use tokio::net::TcpStream;

/// Delay before starting the next address while earlier ones are still pending.
const STAGGER: Duration = Duration::from_millis(250);

/// The address of `host` that accepts a TCP connection first. An IP literal or a name with
/// a single address is returned without connecting. The probe connection is closed.
pub(crate) async fn fastest_addr(host: &str, port: u16) -> io::Result<SocketAddr> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, port));
    }
    let addrs = interleave(tokio::net::lookup_host((host, port)).await?.collect());
    match addrs.as_slice() {
        [] => return Err(io::Error::other(format!("{host} has no addresses"))),
        [one] => return Ok(*one),
        _ => {}
    }
    race(addrs).await
}

/// Connects to each address in turn, `STAGGER` apart, without waiting for earlier ones to
/// fail; the first that connects wins.
async fn race(addrs: Vec<SocketAddr>) -> io::Result<SocketAddr> {
    let mut attempts: FuturesUnordered<_> = addrs
        .into_iter()
        .enumerate()
        .map(|(i, addr)| async move {
            tokio::time::sleep(STAGGER * i as u32).await;
            TcpStream::connect(addr).await.map(|_| addr)
        })
        .collect();
    let mut last = None;
    while let Some(result) = attempts.next().await {
        match result {
            Ok(addr) => return Ok(addr),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("no address reachable")))
}

/// Alternates address families, starting with the resolver's first choice.
fn interleave(addrs: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let Some(first) = addrs.first().map(SocketAddr::is_ipv6) else { return addrs };
    let (mut a, mut b): (Vec<_>, Vec<_>) = addrs.into_iter().partition(|x| x.is_ipv6() == first);
    a.reverse();
    b.reverse();
    let mut out = Vec::with_capacity(a.len() + b.len());
    while !a.is_empty() || !b.is_empty() {
        out.extend(a.pop());
        out.extend(b.pop());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaves_families() {
        let v6 = |n: u16| SocketAddr::new("::1".parse().unwrap(), n);
        let v4 = |n: u16| SocketAddr::new("127.0.0.1".parse().unwrap(), n);
        assert_eq!(interleave(vec![v6(1), v6(2), v6(3), v4(4)]), vec![v6(1), v4(4), v6(2), v6(3)]);
        assert_eq!(interleave(vec![v4(1), v6(2), v4(3)]), vec![v4(1), v6(2), v4(3)]);
    }

    #[tokio::test]
    async fn picks_the_address_that_answers() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        // Literals go straight through without a probe.
        assert_eq!(fastest_addr("127.0.0.1", port).await.unwrap().port(), port);
        assert_eq!(fastest_addr("[::1]", 5).await.unwrap(), "[::1]:5".parse().unwrap());
        // "localhost" usually resolves to ::1 and 127.0.0.1; only the IPv4 one listens.
        let addr = fastest_addr("localhost", port).await.unwrap();
        assert_eq!(addr, SocketAddr::new("127.0.0.1".parse().unwrap(), port));
    }

    #[tokio::test]
    async fn does_not_wait_for_an_address_that_hangs() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let good = listener.local_addr().unwrap();
        // TEST-NET-1 (RFC 5737): never answers, like an IPv6 route that goes nowhere.
        let dead: SocketAddr = "192.0.2.1:5432".parse().unwrap();
        let won = tokio::time::timeout(Duration::from_secs(2), race(vec![dead, good])).await;
        assert_eq!(won.expect("waited on the dead address").unwrap(), good);
    }
}
