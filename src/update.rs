//! `cpush upgrade` and the once-a-day "new version available" notice.
//! Releases come from the GitHub Release built by .github/workflows/release-cli.yml:
//! assets cpush-<platform>[.exe] and cpush-<platform>[.exe].sha256 (same names the Python binary used).

use crate::util::*;
use anyhow::{anyhow, bail, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Set this to your repository (or export CPUSH_UPDATE_REPO). Placeholder until you publish.
pub const DEFAULT_REPO: &str = "OWNER/REPO";
const CHECK_EVERY: i64 = 24 * 3600;

fn repo() -> String { std::env::var("CPUSH_UPDATE_REPO").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| DEFAULT_REPO.into()) }
fn api_base() -> String { std::env::var("CPUSH_UPDATE_API").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "https://api.github.com".into()).trim_end_matches('/').to_string() }

pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let re = regex::Regex::new(r"^v?(\d+)\.(\d+)\.(\d+)").unwrap();
    let c = re.captures(v.trim())?;
    Some((c[1].parse().ok()?, c[2].parse().ok()?, c[3].parse().ok()?))
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    matches!((parse_version(latest), parse_version(current)), (Some(a), Some(b)) if a > b)
}

pub fn asset_name() -> Result<&'static str> {
    let arm = matches!(std::env::consts::ARCH, "aarch64" | "arm");
    match (std::env::consts::OS, arm) {
        ("linux", false) => Ok("cpush-linux-x64"),
        ("macos", true) => Ok("cpush-macos-arm64"),
        ("macos", false) => Ok("cpush-macos-x64"),
        ("windows", _) => Ok("cpush-windows-x64.exe"),
        (os, _) => bail!("No prebuilt binary for {} {}. Build from source: cargo install --path .", os, std::env::consts::ARCH),
    }
}

pub fn latest_release(timeout: u64) -> Result<(String, HashMap<String, String>)> {
    if repo() == "OWNER/REPO" {
        bail!("Update source not configured. Set CPUSH_UPDATE_REPO=owner/repo (or edit DEFAULT_REPO in src/update.rs).");
    }
    let r = reqwest::blocking::Client::builder().timeout(Duration::from_secs(timeout)).build()?
        .get(format!("{}/repos/{}/releases/latest", api_base(), repo()))
        .header("Accept", "application/vnd.github+json").header("User-Agent", format!("cpush/{}", VERSION))
        .send().map_err(|e| anyhow!("Cannot reach the release server: {}", e))?;
    let st = r.status().as_u16();
    if st == 404 { bail!("No release found for {}.", repo()); }
    if st >= 400 { bail!("Release lookup failed [{}].", st); }
    let data: Value = r.json()?;
    let assets = data.arr("assets").iter().map(|a| (a.s("name"), a.s("browser_download_url"))).collect();
    Ok((data.s("tag_name"), assets))
}

fn download(url: &str, dest: &Path) -> Result<()> {
    let mut r = reqwest::blocking::Client::builder().timeout(Duration::from_secs(120)).build()?
        .get(url).header("User-Agent", format!("cpush/{}", VERSION)).send().map_err(|e| anyhow!("Download failed: {}", e))?;
    if r.status().as_u16() >= 400 { bail!("Download failed [{}]: {}", r.status().as_u16(), url); }
    let mut f = std::fs::File::create(dest)?;
    r.copy_to(&mut f).map_err(|e| anyhow!("Download failed: {}", e))?;
    Ok(())
}

/// Swap `target` for `new_path`. The old file is kept as .old until the swap succeeded.
/// Windows cannot delete a running .exe but can rename it, so we always rename first.
pub fn replace_executable(new_path: &Path, target: &Path) -> Result<()> {
    let old = PathBuf::from(format!("{}.old", target.display()));
    let _ = std::fs::remove_file(&old);
    std::fs::rename(target, &old)?;
    let res = std::fs::copy(new_path, target).map(|_| ()).and_then(|_| {
        #[cfg(unix)]
        { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(target, std::fs::Permissions::from_mode(0o755))?; }
        Ok(())
    });
    if let Err(e) = res {
        let _ = std::fs::remove_file(target);
        std::fs::rename(&old, target)?; // roll back
        return Err(e.into());
    }
    let _ = std::fs::remove_file(&old); // Windows: may still be in use; cleaned up on the next upgrade
    Ok(())
}

pub fn upgrade_binary(assets: &HashMap<String, String>, tag: &str, target: &Path) -> Result<()> {
    let name = asset_name()?;
    let sum_name = format!("{}.sha256", name);
    let (Some(bin_url), Some(sum_url)) = (assets.get(name), assets.get(&sum_name)) else {
        bail!("Release {} has no {} (or its .sha256).", tag, name);
    };
    let tmp = tempfile::Builder::new().prefix("cpush-up-").tempdir()?;
    let (bin, sum) = (tmp.path().join(name), tmp.path().join(&sum_name));
    download(bin_url, &bin)?;
    download(sum_url, &sum)?;
    let expect = std::fs::read_to_string(&sum)?.split_whitespace().next().unwrap_or("").to_lowercase();
    if sha256_file(&bin)? != expect { bail!("Checksum mismatch: the download is corrupt. Nothing was changed."); }
    replace_executable(&bin, target).map_err(|e| anyhow!("Cannot replace {} ({}). Re-run with permission to write there.", target.display(), e))
}

/// Returns the process exit code (10 when --check finds an update).
pub fn run_upgrade(check_only: bool, force: bool) -> Result<i32> {
    let (tag, assets) = latest_release(10)?;
    println!("Installed: {}    Latest: {}", VERSION, if tag.is_empty() { "?".to_string() } else { tag.trim_start_matches('v').to_string() });
    if !force && !is_newer(&tag, VERSION) { println!("cpush is up to date."); return Ok(0); }
    if check_only { println!("A newer version is available. Run: cpush upgrade"); return Ok(10); }
    upgrade_binary(&assets, &tag, &std::env::current_exe()?)?;
    println!("Upgraded to {}.", tag.trim_start_matches('v'));
    Ok(0)
}

fn state_path() -> PathBuf {
    config_path().parent().map(|p| p.to_path_buf()).unwrap_or_default().join("update-check.json")
}

/// At most once a day, print a one-line hint to stderr. Never fails, never blocks long.
pub fn maybe_notify() {
    let _ = (|| -> Result<()> {
        let off = |k: &str| std::env::var(k).map(|v| !v.is_empty()).unwrap_or(false);
        if off("CPUSH_NO_UPDATE_CHECK") || off("CI") || repo() == "OWNER/REPO" || !std::io::stderr().is_terminal() { return Ok(()); }
        let path = state_path();
        let mut state: Value = std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs() as i64;
        if now - state["checked"].as_i64().unwrap_or(0) >= CHECK_EVERY {
            let (tag, _) = latest_release(2)?;
            state = serde_json::json!({"checked": now, "latest": tag});
            if let Some(d) = path.parent() { std::fs::create_dir_all(d)?; }
            std::fs::File::create(&path)?.write_all(state.to_string().as_bytes())?;
        }
        let latest = state.s("latest");
        if is_newer(&latest, VERSION) {
            eprintln!("A new cpush version is available ({} -> {}). Run: cpush upgrade", VERSION, latest.trim_start_matches('v'));
        }
        Ok(())
    })();
}
