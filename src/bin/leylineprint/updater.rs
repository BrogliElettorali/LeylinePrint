//! Self-update via GitHub Releases.
//!
//! The repo is private, so the update check and asset downloads need a
//! fine-grained PAT (Contents: read-only, scoped to this repo) embedded at
//! build time:
//!
//! ```sh
//! LEYLINEPRINT_GITHUB_TOKEN=github_pat_… cargo build --release
//! ```
//!
//! The token is read with `option_env!` so it never lands in the source tree.
//! Anyone holding the binary can extract it — keep it read-only and
//! repo-scoped, and rotate it if a build leaks.

use std::{
    fs,
    io::{Read, Write},
    path::Path,
    sync::mpsc::Sender,
    time::{Duration, Instant},
};

use crate::Job;
use serde_json::Value;

/// Update source repository (owner/name).
pub const REPO: &str = "BrogliElettorali/LeylinePrint";
/// Build-time embedded token. Unset or empty means no token.
const TOKEN: Option<&str> = option_env!("LEYLINEPRINT_GITHUB_TOKEN");
/// This build's version, compared against the latest release tag.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// A release asset for the current platform, newer than `CURRENT`.
#[derive(Clone, Debug)]
pub struct Found {
    pub tag: String,
    pub name: String,
    pub url: String,
    pub size: u64,
}

/// What the update worker sends back to the UI thread.
pub enum Msg {
    /// Result of [`check`]; `Ok(None)` means up to date.
    Check(Result<Option<Found>, String>),
    /// Download progress, 0.0–100.0.
    Progress(f32),
    /// Update installed; the app exits and is relaunched by the platform code.
    Done,
    Fail(String),
}

/// UI-facing update state.
#[derive(Clone)]
pub enum State {
    Idle,
    Checking,
    UpToDate,
    Available { found: Found },
    Downloading { found: Found, percent: f32 },
    Failed(String),
}

fn token() -> Option<&'static str> {
    TOKEN.filter(|t| !t.is_empty())
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .build()
        .into()
}

/// Asset-name suffix that identifies the current platform's release file.
fn platform_suffix() -> &'static str {
    #[cfg(target_os = "macos")]
    return "-macos.dmg";
    #[cfg(target_os = "windows")]
    return "-windows-x86_64.zip";
    #[cfg(target_os = "linux")]
    return "-x86_64.AppImage";
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "linux"
    )))]
    ""
}

/// Query the latest release. `Ok(None)` means the current version is still
/// the newest, or the release carries no asset for this platform.
pub fn check() -> Result<Option<Found>, String> {
    let suffix = platform_suffix();
    if suffix.is_empty() {
        return Ok(None);
    }
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let mut req = agent(Duration::from_secs(20))
        .get(&url)
        .header("User-Agent", &format!("LeylinePrint/{CURRENT}"))
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(t) = token() {
        req = req.header("Authorization", &format!("Bearer {t}"));
    }
    let resp = req.call().map_err(|e| match e {
        ureq::Error::StatusCode(404) => {
            "update check failed: HTTP 404 — repo is private and this build has no \
             embedded token (rebuild with LEYLINEPRINT_GITHUB_TOKEN)"
                .to_string()
        }
        other => format!("update check failed: {other}"),
    })?;
    let text = resp
        .into_body()
        .read_to_string()
        .map_err(|e| format!("update check failed: {e}"))?;
    let v: Value = serde_json::from_str(&text)
        .map_err(|e| format!("update check failed: {e}"))?;
    let tag = v["tag_name"]
        .as_str()
        .ok_or("update check failed: malformed release JSON")?;
    if !is_newer(tag, CURRENT) {
        return Ok(None);
    }
    let found = v["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|a| {
            let name = a["name"].as_str()?;
            if !name.ends_with(suffix) {
                return None;
            }
            Some(Found {
                tag: tag.to_string(),
                name: name.to_string(),
                url: a["browser_download_url"].as_str()?.to_string(),
                size: a["size"].as_u64().unwrap_or(0),
            })
        });
    Ok(found)
}

/// True when `tag` (e.g. `v1.2.0`) is strictly newer than `current`.
fn is_newer(tag: &str, current: &str) -> bool {
    match (parse_version(tag), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let s = s.split(['-', '+']).next()?;
    let mut it = s.split('.');
    let a = it.next()?.parse().ok()?;
    let b = it.next().unwrap_or("0").parse().ok()?;
    let c = it.next().unwrap_or("0").parse().ok()?;
    Some((a, b, c))
}

/// Download the asset and install it. Runs on a worker thread; reports
/// progress through `tx` and ends with [`Msg::Done`] or [`Msg::Fail`].
pub fn download_install(found: Found, tx: Sender<Job>) {
    match run(&found, &tx) {
        Ok(()) => {
            let _ = tx.send(Job::Update(Msg::Done));
        }
        Err(e) => {
            let _ = tx.send(Job::Update(Msg::Fail(e)));
        }
    }
}

fn run(found: &Found, tx: &Sender<Job>) -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("leylineprint-update-{}", std::process::id()));
    fs::create_dir_all(&dir).map_err(|e| format!("temp dir: {e}"))?;
    let artifact = dir.join(&found.name);
    download(found, &artifact, tx)?;
    install(&artifact)?;
    // On Windows the relaunch helper still reads the artifact after we exit,
    // so the temp dir is left for it to clean up file-by-file.
    #[cfg(not(target_os = "windows"))]
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

fn download(found: &Found, dest: &Path, tx: &Sender<Job>) -> Result<(), String> {
    let mut req = agent(Duration::from_secs(600))
        .get(&found.url)
        .header("User-Agent", &format!("LeylinePrint/{CURRENT}"))
        .header("Accept", "application/octet-stream");
    if let Some(t) = token() {
        req = req.header("Authorization", &format!("Bearer {t}"));
    }
    let resp = req
        .call()
        .map_err(|e| format!("download failed: {e}"))?;
    let mut reader = resp.into_body().into_reader();
    let mut file = fs::File::create(dest).map_err(|e| format!("write failed: {e}"))?;
    let mut buf = vec![0u8; 64 * 1024];
    let total = found.size.max(1);
    let mut done: u64 = 0;
    let mut last_tick = Instant::now();
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("download failed: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| format!("write failed: {e}"))?;
        done += n as u64;
        if last_tick.elapsed() >= Duration::from_millis(100) {
            let _ = tx.send(Job::Update(Msg::Progress(
                (done as f32 / total as f32 * 100.0).min(100.0),
            )));
            last_tick = Instant::now();
        }
    }
    Ok(())
}

// ---------- platform installers ----------

#[cfg(target_os = "macos")]
fn install(artifact: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
    // …/<Name>.app/Contents/MacOS/<bin>
    let bundle = exe
        .ancestors()
        .nth(3)
        .filter(|p| p.extension().is_some_and(|e| e == "app"))
        .ok_or("running outside a .app bundle — install the update manually")?
        .to_path_buf();
    let dir = artifact.parent().expect("artifact has a parent");
    let mount = dir.join("mnt");
    fs::create_dir_all(&mount).map_err(|e| format!("mount dir: {e}"))?;
    let out = std::process::Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-mountpoint"])
        .arg(&mount)
        .arg(artifact)
        .output()
        .map_err(|e| format!("hdiutil: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "hdiutil attach failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let result = swap_bundle(&mount, &bundle);
    let _ = std::process::Command::new("hdiutil")
        .arg("detach")
        .arg(&mount)
        .status();
    result?;
    std::process::Command::new("open")
        .arg(&bundle)
        .spawn()
        .map_err(|e| format!("relaunch: {e}"))?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn swap_bundle(mount: &Path, bundle: &Path) -> Result<(), String> {
    let src = fs::read_dir(mount)
        .map_err(|e| format!("mount: {e}"))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "app"))
        .ok_or("no .app inside the disk image")?;
    let parent = bundle
        .parent()
        .ok_or("bundle has no parent directory")?
        .to_path_buf();
    let name = bundle
        .file_name()
        .ok_or("bundle has no name")?
        .to_string_lossy()
        .into_owned();
    let staging = parent.join(format!("{name}.updating"));
    let old = parent.join(format!("{name}.old"));
    let _ = fs::remove_dir_all(&staging);
    let _ = fs::remove_dir_all(&old);
    let ok = std::process::Command::new("ditto")
        .arg(&src)
        .arg(&staging)
        .status()
        .map_err(|e| format!("ditto: {e}"))?
        .success();
    if !ok {
        return Err("ditto failed".to_string());
    }
    // rename is atomic within the same volume; roll back if the swap fails
    fs::rename(bundle, &old).map_err(|e| format!("replace failed (permissions?): {e}"))?;
    if let Err(e) = fs::rename(&staging, bundle) {
        let _ = fs::rename(&old, bundle);
        return Err(format!("replace failed: {e}"));
    }
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

#[cfg(target_os = "windows")]
fn install(artifact: &Path) -> Result<(), String> {
    use std::{io::BufReader, os::windows::process::CommandExt};
    const NO_WINDOW: u32 = 0x0800_0000;

    let exe = std::env::current_exe().map_err(|e| format!("current exe: {e}"))?;
    let dir = artifact.parent().expect("artifact has a parent");
    let out_dir = dir.join("exe");
    fs::create_dir_all(&out_dir).map_err(|e| format!("temp dir: {e}"))?;

    let file = fs::File::open(artifact).map_err(|e| format!("zip: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(BufReader::new(file)).map_err(|e| format!("zip: {e}"))?;
    // collect names first: by_name needs &mut archive while file_names borrows it
    let names: Vec<String> = archive
        .file_names()
        .map(|n| n.map(|c| c.into_owned()).map_err(|e| format!("zip: {e}")))
        .collect::<Result<Vec<_>, String>>()?;
    let mut new_exe = None;
    for name in names {
        if !name.to_ascii_lowercase().ends_with(".exe") {
            continue;
        }
        let mut entry = archive.by_name(&name).map_err(|e| format!("zip: {e}"))?;
        let base = Path::new(&name)
            .file_name()
            .ok_or("archive entry has no file name")?;
        let dest = out_dir.join(base);
        let mut out = fs::File::create(&dest).map_err(|e| format!("write failed: {e}"))?;
        std::io::copy(&mut entry, &mut out).map_err(|e| format!("write failed: {e}"))?;
        new_exe = Some(dest);
        break;
    }
    let new_exe = new_exe.ok_or("no .exe inside the archive")?;

    // A running Windows executable cannot be overwritten, so a detached
    // helper waits for this process to exit, copies, relaunches, cleans up.
    let script = dir.join("update.ps1");
    fs::write(
        &script,
        format!(
            "$ErrorActionPreference='Stop'\r\n\
             $exe='{}'\r\n$src='{}'\r\n\
             for($i=0;$i -lt 60;$i++){{ try {{ Copy-Item -LiteralPath $src -Destination $exe -Force; break }} catch {{ Start-Sleep -Milliseconds 500 }} }}\r\n\
             Start-Process -FilePath $exe\r\n\
             Remove-Item -LiteralPath $src -Force -ErrorAction SilentlyContinue\r\n",
            ps_escape(&exe),
            ps_escape(&new_exe)
        ),
    )
    .map_err(|e| format!("script: {e}"))?;
    std::process::Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .creation_flags(NO_WINDOW)
        .spawn()
        .map_err(|e| format!("relaunch helper: {e}"))?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn ps_escape(p: &Path) -> String {
    p.to_string_lossy().replace('\'', "''")
}

#[cfg(target_os = "linux")]
fn install(artifact: &Path) -> Result<(), String> {
    use std::{
        fs::PermissionsExt,
        os::unix::process::CommandExt,
        path::PathBuf,
    };

    let appimage = std::env::var("APPIMAGE")
        .map_err(|_| "not running as an AppImage — install the update manually")?;
    let appimage = PathBuf::from(appimage);
    let mut staging_os = appimage.as_os_str().to_os_string();
    staging_os.push(".new");
    let staging = PathBuf::from(staging_os);
    fs::copy(artifact, &staging).map_err(|e| format!("copy: {e}"))?;
    fs::set_permissions(&staging, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("chmod: {e}"))?;
    fs::rename(&staging, &appimage).map_err(|e| format!("replace: {e}"))?;
    std::process::Command::new(&appimage)
        .process_group(0) // detach: survives our exit
        .spawn()
        .map_err(|e| format!("relaunch: {e}"))?;
    Ok(())
}

#[cfg(not(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "linux"
)))]
fn install(_artifact: &Path) -> Result<(), String> {
    Err("unsupported platform".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_ordering() {
        assert!(is_newer("v1.1.3", "1.1.2"));
        assert!(is_newer("1.2", "1.1.9"));
        assert!(!is_newer("v1.1.2", "1.1.2"));
        assert!(!is_newer("v1.1.1", "1.1.2"));
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("garbage"), None);
    }
}