//! Self-update from the latest GitHub release.
//!
//! The AppImage replaces itself and relaunches; Windows runs the NSIS installer.
//! Everything else (the .deb, Android) opens the download in the browser, since
//! installing there needs root or an Android install intent.

const REPO: &str = "Immernachtreich/nidoran";

#[derive(Clone, PartialEq, Debug)]
pub struct Release {
    pub tag: String,
    page: String,
    /// The asset this platform installs from, if the release has one.
    asset: Option<String>,
}

impl Release {
    /// Whether `install` updates in place rather than opening the browser.
    pub fn in_place(&self) -> bool {
        self.asset.is_some() && installer_suffix().is_some()
    }
}

/// `Some` when the latest release is newer than this build.
pub async fn check() -> Result<Option<Release>, String> {
    blocking(|| {
        let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
        let body = agent()
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .call()
            .map_err(|e| e.to_string())?
            .body_mut()
            .read_to_string()
            .map_err(|e| e.to_string())?;
        let json: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        let tag = json["tag_name"].as_str().unwrap_or_default().to_string();
        if !newer(&tag, env!("CARGO_PKG_VERSION")) {
            return Ok(None);
        }
        let want = installer_suffix().or(browser_suffix());
        let asset = json["assets"].as_array().and_then(|assets| {
            assets.iter().find_map(|a| {
                let name = a["name"].as_str()?;
                let url = a["browser_download_url"].as_str()?;
                // Only follow downloads from GitHub itself.
                (want.is_some_and(|w| name.ends_with(w)) && url.starts_with("https://github.com/"))
                    .then(|| url.to_string())
            })
        });
        let page = json["html_url"].as_str().unwrap_or_default().to_string();
        Ok(Some(Release { tag, page, asset }))
    })
    .await
}

/// Installs the update and restarts, or opens the download in the browser.
pub async fn install(release: Release) -> Result<(), String> {
    if !release.in_place() {
        let url = release.asset.unwrap_or(release.page);
        return webbrowser::open(&url).map_err(|e| e.to_string());
    }
    let url = release.asset.unwrap_or_default();
    blocking(move || {
        let target = download_target()?;
        let part = target.with_extension("part");
        let mut resp = agent().get(&url).call().map_err(|e| e.to_string())?;
        let mut file = std::fs::File::create(&part).map_err(|e| e.to_string())?;
        std::io::copy(&mut resp.body_mut().as_reader(), &mut file).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        drop(file);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
        }
        // Same directory, so this is an atomic swap even over the running AppImage.
        std::fs::rename(&part, &target).map_err(|e| e.to_string())?;
        std::process::Command::new(&target)
            .spawn()
            .map_err(|e| e.to_string())?;
        std::process::exit(0)
    })
    .await
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(concat!("nidoran/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

/// The asset suffix this build can install itself from.
fn installer_suffix() -> Option<&'static str> {
    if cfg!(windows) {
        Some("-setup.exe")
    } else if cfg!(target_os = "linux") && std::env::var_os("APPIMAGE").is_some() {
        Some(".AppImage")
    } else {
        None
    }
}

/// The asset to hand to the browser when installing in place isn't possible.
fn browser_suffix() -> Option<&'static str> {
    if cfg!(target_os = "android") {
        Some(".apk")
    } else if cfg!(target_os = "linux") {
        Some(".deb")
    } else {
        None
    }
}

fn download_target() -> Result<std::path::PathBuf, String> {
    if cfg!(windows) {
        Ok(std::env::temp_dir().join("nidoran-setup.exe"))
    } else {
        std::env::var_os("APPIMAGE")
            .map(Into::into)
            .ok_or_else(|| "not running from an AppImage".to_string())
    }
}

/// Compares `v1.2.3`-style tags numerically; anything unparsable is not newer.
fn newer(tag: &str, current: &str) -> bool {
    let parse = |v: &str| -> Option<Vec<u64>> {
        v.trim_start_matches('v')
            .split('.')
            .map(|p| p.parse().ok())
            .collect()
    };
    match (parse(tag), parse(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::newer;

    #[test]
    fn compares_versions() {
        assert!(newer("v0.2.0", "0.1.0"));
        assert!(newer("v0.10.0", "0.9.9"));
        assert!(newer("1.0.0.1", "1.0.0"));
        assert!(!newer("v0.1.0", "0.1.0"));
        assert!(!newer("v0.0.9", "0.1.0"));
        assert!(!newer("build-12", "0.1.0"));
    }
}
