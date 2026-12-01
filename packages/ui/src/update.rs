//! Self-update from the latest GitHub release.
//!
//! The AppImage replaces itself and relaunches. Windows runs the NSIS installer
//! silently (`/S`) into the current install folder once the app has exited, then
//! relaunches it (see `relaunch_after_install`). Android downloads the APK and
//! opens the system installer on it (see `android`), which asks the user once to
//! confirm; no app can update itself without that. The .deb opens in the
//! browser, since installing it needs root.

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
        finish(&target)
    })
    .await
}

/// Starts a hidden PowerShell that waits for this process to exit (the installer
/// can't overwrite the running exe), runs the installer silently into the folder
/// this exe lives in, and starts the app again, even if the install failed.
#[cfg(windows)]
fn relaunch_after_install(installer: &std::path::Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe
        .parent()
        .ok_or("can't find the install folder")?
        .to_path_buf();
    // PowerShell single-quoted strings escape ' as ''.
    let q = |p: &std::path::Path| p.display().to_string().replace('\'', "''");
    // One argument string: NSIS wants `/D=` last and unquoted, even with spaces.
    let script = format!(
        "Wait-Process -Id {pid} -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 500; \
         Start-Process -Wait -FilePath '{setup}' -ArgumentList '/S /D={dir}'; \
         Start-Process -FilePath '{exe}'",
        pid = std::process::id(),
        setup = q(installer),
        dir = q(&dir),
        exe = q(&exe),
    );
    std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
        ])
        .arg(script)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Hands the downloaded file over: the installer stops and replaces the app itself.
#[cfg(target_os = "android")]
fn finish(apk: &std::path::Path) -> Result<(), String> {
    android::open_installer(apk)
}

/// Starts the new AppImage, or the silent installer on Windows, and exits.
#[cfg(not(target_os = "android"))]
fn finish(target: &std::path::Path) -> Result<(), String> {
    #[cfg(windows)]
    relaunch_after_install(target)?;
    #[cfg(not(windows))]
    std::process::Command::new(target)
        .spawn()
        .map_err(|e| e.to_string())?;
    std::process::exit(0)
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
    } else if cfg!(target_os = "android") {
        Some(".apk")
    } else if cfg!(target_os = "linux") && std::env::var_os("APPIMAGE").is_some() {
        Some(".AppImage")
    } else {
        None
    }
}

/// The asset to hand to the browser when installing in place isn't possible.
fn browser_suffix() -> Option<&'static str> {
    if cfg!(target_os = "linux") {
        Some(".deb")
    } else {
        None
    }
}

#[cfg(target_os = "android")]
fn download_target() -> Result<std::path::PathBuf, String> {
    // The `cache-path` that the patched manifest's FileProvider shares (see
    // .github/scripts/android-package.sh).
    let dir = android::cache_dir()?.join("updates");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("nidoran.apk"))
}

#[cfg(not(target_os = "android"))]
fn download_target() -> Result<std::path::PathBuf, String> {
    if cfg!(windows) {
        Ok(std::env::temp_dir().join("nidoran-setup.exe"))
    } else {
        std::env::var_os("APPIMAGE")
            .map(Into::into)
            .ok_or_else(|| "not running from an AppImage".to_string())
    }
}

/// JNI calls on the activity tao hands to `ndk_context`.
#[cfg(target_os = "android")]
mod android {
    use jni::objects::{JClass, JObject, JString, JValue};
    use jni::JNIEnv;
    use std::path::{Path, PathBuf};

    /// Runs `f` on this thread with the activity, turning a Java exception into its message.
    fn with_activity<T>(
        f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<T>,
    ) -> Result<T, String> {
        let ctx = ndk_context::android_context();
        // SAFETY: tao stores the process's JavaVM and a global ref to the activity, both
        // valid for the life of the app.
        let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.map_err(|e| e.to_string())?;
        let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
        let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
        let result = f(&mut env, &activity);
        if !env.exception_check().unwrap_or(false) {
            return result.map_err(|e| e.to_string());
        }
        let thrown = env.exception_occurred();
        let _ = env.exception_clear();
        let message = thrown
            .ok()
            .and_then(|t| {
                env.call_method(&t, "toString", "()Ljava/lang/String;", &[])
                    .ok()
            })
            .and_then(|v| v.l().ok())
            .and_then(|s| string(&mut env, s).ok());
        Err(message.unwrap_or_else(|| "Java exception".to_string()))
    }

    fn string(env: &mut JNIEnv, obj: JObject) -> jni::errors::Result<String> {
        Ok(env.get_string(&JString::from(obj))?.into())
    }

    /// `Context.getCacheDir()`.
    pub fn cache_dir() -> Result<PathBuf, String> {
        with_activity(|env, activity| {
            let dir = env
                .call_method(activity, "getCacheDir", "()Ljava/io/File;", &[])?
                .l()?;
            let path = env
                .call_method(&dir, "getAbsolutePath", "()Ljava/lang/String;", &[])?
                .l()?;
            Ok(string(env, path)?.into())
        })
    }

    /// Opens the system package installer on `apk` through the FileProvider that
    /// .github/scripts/android-package.sh adds to the manifest (authority `<package>.updates`).
    pub fn open_installer(apk: &Path) -> Result<(), String> {
        let apk = apk.to_string_lossy().into_owned();
        with_activity(|env, activity| {
            let package = env
                .call_method(activity, "getPackageName", "()Ljava/lang/String;", &[])?
                .l()?;
            let package = string(env, package)?;
            let authority = env.new_string(format!("{package}.updates"))?;
            // androidx classes aren't visible to FindClass from a native thread; ask the app's loader.
            let loader = env
                .call_method(activity, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?
                .l()?;
            let name = env.new_string("androidx.core.content.FileProvider")?;
            let provider = env
                .call_method(
                    &loader,
                    "loadClass",
                    "(Ljava/lang/String;)Ljava/lang/Class;",
                    &[JValue::from(&name)],
                )?
                .l()?;
            let path = env.new_string(apk)?;
            let file = env.new_object(
                "java/io/File",
                "(Ljava/lang/String;)V",
                &[JValue::from(&path)],
            )?;
            let uri = env
                .call_static_method(
                    JClass::from(provider),
                    "getUriForFile",
                    "(Landroid/content/Context;Ljava/lang/String;Ljava/io/File;)Landroid/net/Uri;",
                    &[
                        JValue::from(activity),
                        JValue::from(&authority),
                        JValue::from(&file),
                    ],
                )?
                .l()?;
            let action = env.new_string("android.intent.action.VIEW")?;
            let intent = env.new_object(
                "android/content/Intent",
                "(Ljava/lang/String;)V",
                &[JValue::from(&action)],
            )?;
            let mime = env.new_string("application/vnd.android.package-archive")?;
            env.call_method(
                &intent,
                "setDataAndType",
                "(Landroid/net/Uri;Ljava/lang/String;)Landroid/content/Intent;",
                &[JValue::from(&uri), JValue::from(&mime)],
            )?;
            const FLAG_GRANT_READ_URI_PERMISSION: i32 = 0x1;
            const FLAG_ACTIVITY_NEW_TASK: i32 = 0x1000_0000;
            env.call_method(
                &intent,
                "addFlags",
                "(I)Landroid/content/Intent;",
                &[JValue::Int(
                    FLAG_GRANT_READ_URI_PERMISSION | FLAG_ACTIVITY_NEW_TASK,
                )],
            )?;
            env.call_method(
                activity,
                "startActivity",
                "(Landroid/content/Intent;)V",
                &[JValue::from(&intent)],
            )?;
            Ok(())
        })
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
