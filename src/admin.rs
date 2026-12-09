//! login / access keys / apps / deployments.

use crate::util::*;
use anyhow::{bail, Result};
use serde_json::{json, Value};

pub fn login(server: &str, access_key: Option<String>) -> Result<()> {
    let server = server.trim_end_matches('/').to_string();
    let key = match access_key {
        Some(k) => k,
        None => rpassword::prompt_password("Access key: ").map_err(|_| anyhow::anyhow!("No access key given. Use --access-key <key>."))?,
    };
    if key.trim().is_empty() {
        bail!("The access key is empty. If you used --access-key \"$CPUSH_ADMIN_KEY\", that variable is not set in this shell.");
    }
    let res = Api::new(Some(&server), Some(key.trim()))?.call("POST", "/login", None)?;
    save_config(&json!({"server": server, "accessKey": key.trim()}))?;
    println!("Logged in to {} as '{}'. Config saved to {}", server, res.s("name"), config_path().display());
    Ok(())
}

pub fn logout() -> Result<()> {
    let _ = std::fs::remove_file(config_path());
    println!("Logged out.");
    Ok(())
}

pub fn whoami() -> Result<()> {
    let api = Api::new(None, None)?;
    let res = api.call("GET", "/me", None)?;
    println!("{} @ {}", res.s("name"), api.server);
    Ok(())
}

pub fn key_add(name: &str) -> Result<()> {
    let res = Api::new(None, None)?.call("POST", "/access-keys", Some(json!({"name": name})))?;
    println!("Access key '{}' created. Save it now; it will not be shown again:\n\n  {}\n", res.s("name"), res.s("key"));
    Ok(())
}

pub fn key_ls() -> Result<()> {
    let rows: Vec<Vec<String>> = Api::new(None, None)?.call("GET", "/access-keys", None)?
        .as_array().cloned().unwrap_or_default().iter().map(|k| vec![k.s("name"), fmt_time(k.i("createdTime"))]).collect();
    table(&["Name", "Created"], &rows);
    Ok(())
}

pub fn key_rm(name: &str) -> Result<()> {
    Api::new(None, None)?.call("DELETE", &format!("/access-keys/{}", q(name)), None)?;
    println!("Access key '{}' removed.", name);
    Ok(())
}

pub fn app_add(name: &str) -> Result<()> {
    let res = Api::new(None, None)?.call("POST", "/apps", Some(json!({"name": name})))?;
    println!("Successfully added the '{}' app, along with the following default deployments:", name);
    let rows: Vec<Vec<String>> = res.arr("deployments").iter().map(|d| vec![d.s("name"), d.s("key")]).collect();
    table(&["Name", "Deployment Key"], &rows);
    Ok(())
}

pub fn app_ls() -> Result<()> {
    let apps = Api::new(None, None)?.call("GET", "/apps", None)?;
    let rows: Vec<Vec<String>> = apps.as_array().cloned().unwrap_or_default().iter().map(|x| {
        let deps: Vec<String> = x.arr("deployments").iter().map(|d| d.as_str().unwrap_or("").to_string()).collect();
        vec![x.s("name"), deps.join(", ")]
    }).collect();
    table(&["Name", "Deployments"], &rows);
    Ok(())
}

pub fn app_rm(name: &str, yes: bool) -> Result<()> {
    if !yes && !confirm(&format!("Delete app '{}' and all its releases? (y/N) ", name)) {
        println!("Aborted.");
        return Ok(());
    }
    Api::new(None, None)?.call("DELETE", &format!("/apps/{}", q(name)), None)?;
    println!("Successfully removed the '{}' app.", name);
    Ok(())
}

pub fn app_rename(name: &str, new_name: &str) -> Result<()> {
    Api::new(None, None)?.call("PATCH", &format!("/apps/{}", q(name)), Some(json!({"name": new_name})))?;
    println!("Successfully renamed the '{}' app to '{}'.", name, new_name);
    Ok(())
}

pub fn app_signing_key(name: &str, public_key: Option<String>, clear: bool) -> Result<()> {
    let api = Api::new(None, None)?;
    let path = format!("/apps/{}/signing-key", q(name));
    let res = if public_key.is_some() || clear {
        let pem = match public_key {
            Some(p) => std::fs::read_to_string(&p).map_err(|e| anyhow::anyhow!("Cannot read {}: {}", p, e))?,
            None => String::new(),
        };
        api.call("PUT", &path, Some(json!({"publicKey": pem})))?
    } else {
        api.call("GET", &path, None)?
    };
    if res.b("enforced") {
        println!("'{}': signing enforced. Uploads must be signed with the key {}", name, res.s("fingerprint"));
    } else {
        println!("'{}': no signing key registered (unsigned uploads accepted).", name);
    }
    Ok(())
}

pub fn dep_add(app: &str, name: &str) -> Result<()> {
    let d = Api::new(None, None)?.call("POST", &format!("/apps/{}/deployments", q(app)), Some(json!({"name": name})))?;
    println!("Successfully added the '{}' deployment with key '{}' to the '{}' app.", d.s("name"), d.s("key"), app);
    Ok(())
}

pub fn metrics_text(rel: &Value) -> String {
    let m = &rel["metrics"];
    let (installed, downloaded, failed) = (m.i("installed"), m.i("downloaded"), m.i("failed"));
    if installed == 0 && downloaded == 0 && failed == 0 && rel.i("rollout") == 100 && !rel.b("isDisabled") {
        return "No installs recorded".into();
    }
    let (active, total) = (m.i("active"), m.i("totalActive"));
    let p = if total != 0 { 100.0 * active as f64 / total as f64 } else { 0.0 };
    let rounded = py_round(p);
    let mut lines = vec![format!("Active: {}% ({} of {})", rounded as i64, active, total), format!("Total: {}", installed)];
    if failed != 0 { lines.push(format!("Failed: {}", failed)); }
    if rel.i("rollout") != 100 { lines.push(format!("Rollout: {}%", rel.i("rollout"))); }
    if rel.b("isDisabled") { lines.push("Disabled: Yes".into()); }
    lines.join("\n")
}

pub fn dep_ls(app: &str, keys: bool) -> Result<()> {
    let deps = Api::new(None, None)?.call("GET", &format!("/apps/{}/deployments", q(app)), None)?;
    let mut headers = vec!["Name"];
    if keys { headers.push("Deployment Key"); }
    headers.extend(["Update Metadata", "Install Metrics"]);
    let mut rows = vec![];
    for d in deps.as_array().cloned().unwrap_or_default() {
        let mut row = vec![d.s("name")];
        if keys { row.push(d.s("key")); }
        let r = &d["latestRelease"];
        if r.is_object() {
            let mut meta = format!(
                "Label: {}\nApp Version: {}\nMandatory: {}\nRelease Time: {}\nReleased By: {}\nSize: {}",
                r.s("label"), r.s("appVersion"), if r.b("isMandatory") { "Yes" } else { "No" },
                fmt_time(r.i("uploadTime")), { let x = r.s("releasedBy"); if x.is_empty() { "-".into() } else { x } },
                fmt_size(r.i("size")));
            if !r.s("description").is_empty() { meta.push_str(&format!("\nDescription: {}", r.s("description"))); }
            row.push(meta);
            row.push(metrics_text(r));
        } else {
            row.push("No releases".into());
            row.push("-".into());
        }
        rows.push(row);
    }
    table(&headers, &rows);
    Ok(())
}

pub fn dep_rm(app: &str, name: &str, yes: bool) -> Result<()> {
    if !yes && !confirm(&format!("Delete deployment '{}' and its releases? (y/N) ", name)) {
        println!("Aborted.");
        return Ok(());
    }
    Api::new(None, None)?.call("DELETE", &format!("/apps/{}/deployments/{}", q(app), q(name)), None)?;
    println!("Successfully removed the '{}' deployment from the '{}' app.", name, app);
    Ok(())
}

pub fn dep_rename(app: &str, name: &str, new_name: &str) -> Result<()> {
    Api::new(None, None)?.call("PATCH", &format!("/apps/{}/deployments/{}", q(app), q(name)), Some(json!({"name": new_name})))?;
    println!("Successfully renamed the '{}' deployment to '{}'.", name, new_name);
    Ok(())
}

pub fn dep_clear(app: &str, name: &str, yes: bool) -> Result<()> {
    if !yes && !confirm(&format!("Clear ALL release history of '{}'? (y/N) ", name)) {
        println!("Aborted.");
        return Ok(());
    }
    Api::new(None, None)?.call("DELETE", &format!("/apps/{}/deployments/{}/history", q(app), q(name)), None)?;
    println!("Successfully cleared the release history of the '{}' deployment.", name);
    Ok(())
}

pub fn devices_text(dv: &Value) -> String {
    if !dv.is_object() { return "-".into(); }
    if dv.i("running") == 0 && dv.i("targeted") == 0 { return "No devices seen".into(); }
    let mut lines = vec![format!("Running: {} ({})", dv.i("running"), pct(dv.f("runningPercent")))];
    let b = if dv["baseline"].is_object() { dv["baseline"].clone() } else {
        json!({"targeted": dv["targeted"], "migrated": dv["migrated"], "left": dv["pending"],
               "migratedPercent": dv["migratedPercent"], "leftPercent": dv["leftPercent"]})
    };
    if b.i("targeted") != 0 {
        lines.push(format!("Migrated: {} ({}/{})", pct(b.f("migratedPercent")), b.i("migrated"), b.i("targeted")));
        if b.i("left") != 0 { lines.push(format!("Left: {} ({})", pct(b.f("leftPercent")), b.i("left"))); }
    }
    let ni = &dv["newInstalls"];
    if ni.is_object() && ni.i("devices") != 0 {
        lines.push(format!("New installs: {} ({} on it)", ni.i("devices"), ni.i("onRelease")));
    }
    lines.join("\n")
}

pub fn dep_history(app: &str, name: &str, oldest_first: bool, active_days: i64) -> Result<()> {
    let hist = Api::new(None, None)?.call("GET", &format!("/apps/{}/deployments/{}/history?activeDays={}", q(app), q(name), active_days), None)?;
    let mut hist = hist.as_array().cloned().unwrap_or_default();
    if hist.is_empty() { println!("No releases yet."); return Ok(()); }
    if !oldest_first { hist.reverse(); }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs() as i64;
    let mut rows = vec![];
    for r in &hist {
        let mut when = fmt_time(r.i("uploadTime"));
        if !r.s("releasedBy").is_empty() { when.push_str(&format!("\nby {}", r.s("releasedBy"))); }
        match r.s("releaseMethod").as_str() {
            "Promote" => when.push_str(&format!("\nPromoted {} from {}", r.s("originalLabel"), r.s("originalDeployment"))),
            "Rollback" => when.push_str(&format!("\nRolled back to {}", r.s("originalLabel"))),
            _ => {}
        }
        let mut dev = devices_text(&r["devices"]);
        if r.b("keep") {
            dev.push_str("\nPinned (never expires)");
        } else if r.i("expiresAt") != 0 {
            let secs = r.i("expiresAt") - now;
            let days = (secs + 86399).div_euclid(86400); // ceil
            dev.push_str(&format!("\nExpires in {}d", days.max(0)));
        }
        rows.push(vec![r.s("label"), when, r.s("appVersion"), if r.b("isMandatory") { "Yes".into() } else { "No".into() },
                       r.s("description"), metrics_text(r), dev]);
    }
    let last = format!("Devices (last {}d)", active_days);
    table(&["Label", "Release Time", "App Version", "Mandatory", "Description", "Install Metrics", &last], &rows);
    Ok(())
}
