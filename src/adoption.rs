//! adoption / devices / halt / resume / release-rm / expiry / keep / audit.

use crate::util::*;
use anyhow::{bail, Result};
use serde_json::{json, Value};

fn get_adoption(app: &str, dep: &str, days: i64) -> Result<Value> {
    Api::new(None, None)?.call("GET", &format!("/apps/{}/deployments/{}/adoption?activeDays={}", q(app), q(dep), days), None)
}

fn pick_release(res: &Value, label: &Option<String>) -> Result<Value> {
    let rels = res.arr("releases");
    if rels.is_empty() { bail!("No releases in '{}/{}' yet.", res.s("app"), res.s("deployment")); }
    match label {
        None => Ok(rels[0].clone()),
        Some(l) => rels.into_iter().find(|r| &r.s("label") == l).ok_or_else(|| anyhow::anyhow!("Release '{}' not found.", l)),
    }
}

pub struct Sel { pub app: String, pub deployment_name: String, pub label: Option<String>, pub active_days: i64 }

pub fn adoption(s: &Sel, all: bool) -> Result<()> {
    let res = get_adoption(&s.app, &s.deployment_name, s.active_days)?;
    println!("Deployment {}/{}: {} device(s) seen in the last {} day(s).", s.app, s.deployment_name, res.i("activeDevices"), res.i("activeDays"));
    if all {
        let rows: Vec<Vec<String>> = res.arr("releases").iter().map(|r| {
            let bl = &r["baseline"];
            vec![format!("{}{}", r.s("label"), if r.b("isDisabled") { " (halted)" } else { "" }), r.s("appVersion"), r.i("running").to_string(),
                 pct(r.f("runningPercent")), bl.i("targeted").to_string(), pct(bl.f("migratedPercent")), bl.i("left").to_string(),
                 pct(bl.f("leftPercent")), r["newInstalls"].i("devices").to_string()]
        }).collect();
        if rows.is_empty() { println!("No releases yet."); return Ok(()); }
        table(&["Release", "Target Binary", "Devices Running", "% of Active", "Existing Targeted", "Migrated", "Left (devices)", "Left", "New Installs"], &rows);
        return Ok(());
    }
    let r = pick_release(&res, &s.label)?;
    let mut flags = vec![];
    if r.b("isDisabled") { flags.push("HALTED".to_string()); }
    if r.b("isMandatory") { flags.push("mandatory".into()); }
    if r.i("rollout") != 100 { flags.push(format!("rollout {}%", r.i("rollout"))); }
    let flags = flags.join(", ");
    println!("\nRelease {}  (target binary {}{})", r.s("label"), r.s("appVersion"), if flags.is_empty() { String::new() } else { format!(", {}", flags) });
    let (bl, ni) = (&r["baseline"], &r["newInstalls"]);
    let lbl = r.s("label");
    println!("  Devices that existed when {} was published and target it: {}", lbl, bl.i("targeted"));
    println!("    Migrated (now running {}):   {}  ({})", lbl, bl.i("migrated"), pct(bl.f("migratedPercent")));
    println!("    Left behind:                 {}  ({})", bl.i("left"), pct(bl.f("leftPercent")));
    println!("      downloaded, not installed: {}", bl.i("downloadedNotInstalled"));
    println!("      not downloaded yet:        {}", bl.i("notDownloaded"));
    println!("  New installs since it was published: {}  ({} already on {})  <- not counted as migration", ni.i("devices"), ni.i("onRelease"), lbl);
    if r.i("supersededByNewer") != 0 { println!("  Already on a newer release: {} (not counted)", r.i("supersededByNewer")); }
    println!("  Not targeted (other binary versions / outside rollout): {}", r.i("notTargeted"));
    println!("  All targeted devices incl. new installs: {} migrated, {} left", r.i("migrated"), r.i("pending"));
    if let Some(by) = r["byAppVersion"].as_object() {
        if !by.is_empty() {
            println!("\n  By binary version:");
            let mut keys: Vec<&String> = by.keys().collect();
            keys.sort();
            let rows: Vec<Vec<String>> = keys.iter().map(|k| vec![(*k).clone(), by[*k].i("migrated").to_string(), by[*k].i("pending").to_string()]).collect();
            table(&["Binary", "Migrated", "Left"], &rows);
        }
    }
    if r.b("isDisabled") && r.i("pending") != 0 {
        println!("\nNote: this release is halted, so the {} device(s) left will not receive it.", r.i("pending"));
    }
    println!("\nA reinstalled app is a new device id unless the SDK id is stable (see README 'Stable device id'), so an old id of a reinstalled phone stays under 'left behind' until it ages out of the window.");
    println!("\nOnly devices that checked in during the last {} day(s) are counted; a device that has not opened the app since is not in these figures.", res.i("activeDays"));
    Ok(())
}

pub struct DevOpts { pub app: Option<String>, pub deployment_name: String, pub label: Option<String>, pub active_days: i64, pub state: Option<String>, pub csv: bool, pub backfill: bool }

fn when(t: i64) -> String { fmt_time(t) }

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

pub fn devices(o: &DevOpts) -> Result<()> {
    let api = Api::new(None, None)?;
    if !o.backfill && o.app.is_none() { bail!("Give the app name (or use --backfill)."); }
    if o.backfill {
        let res = api.call("POST", "/devices/backfill", None)?;
        println!("Backfilled {} device(s) from the audit log ({} skipped: already known or no binary version).", res.i("added"), res.i("skipped"));
        return Ok(());
    }
    let app = o.app.clone().unwrap();
    let mut path = format!("/apps/{}/deployments/{}/devices?activeDays={}", q(&app), q(&o.deployment_name), o.active_days);
    if let Some(l) = &o.label { path.push_str(&format!("&label={}", q(l))); }
    let res = api.call("GET", &path, None)?;
    let mut devs = res.arr("devices");
    if let Some(st) = &o.state { devs.retain(|d| { let s = d.s("state"); s.ends_with(st.as_str()) || &s == st }); }
    let name_of = |s: &str| -> String {
        match s {
            "migrated" => "migrated", "downloaded" => "downloaded, not installed", "not_downloaded" => "left: not downloaded",
            "newer" => "on a newer release", "not_targeted" => "not targeted", "new_install_migrated" => "new install, on it",
            "new_install_downloaded" => "new install, downloaded", "new_install_not_downloaded" => "new install, not on it",
            "new_install_newer" => "new install, newer", "" => "-", other => other,
        }.to_string()
    };
    if o.csv {
        println!("client_id,binary_version,running,downloaded,state_vs_{},first_seen,last_seen", res.s("release"));
        for d in &devs {
            println!("{}", [d.s("clientId"), d.s("appVersion"), d.s("running"), d.s("downloaded"), d.s("state"), when(d.i("firstSeen")), when(d.i("lastSeen"))]
                .iter().map(|x| csv_field(x)).collect::<Vec<_>>().join(","));
        }
        return Ok(());
    }
    println!("{}/{}: {} device(s) seen in the last {} day(s); status is relative to release {}.", app, o.deployment_name, devs.len(), res.i("activeDays"), res.s("release"));
    if devs.is_empty() { println!("No devices."); return Ok(()); }
    let dash = |s: String| if s.is_empty() { "-".to_string() } else { s };
    let rows: Vec<Vec<String>> = devs.iter().map(|d| vec![d.s("clientId"), d.s("appVersion"), d.s("running"), dash(d.s("downloaded")), name_of(&d.s("state")), when(d.i("firstSeen")), when(d.i("lastSeen"))]).collect();
    table(&["Client ID", "Binary", "Running", "Downloaded", "Status", "First Seen", "Last Seen"], &rows);
    Ok(())
}

fn set_disabled(s: &Sel, disabled: bool) -> Result<()> {
    let res = get_adoption(&s.app, &s.deployment_name, s.active_days)?;
    let r = pick_release(&res, &s.label)?;
    let body = json!({"label": r.s("label"), "isDisabled": disabled});
    Api::new(None, None)?.call("PATCH", &format!("/apps/{}/deployments/{}/release", q(&s.app), q(&s.deployment_name)), Some(body))?;
    if disabled {
        println!("Halted {} of '{}/{}': no new device will be offered it.", r.s("label"), s.app, s.deployment_name);
        if r.i("running") != 0 {
            println!("{} active device(s) already run it; halting does not remove it from them. To move them back, run: cpush rollback {} {}", r.i("running"), s.app, s.deployment_name);
        }
    } else {
        println!("Resumed {} of '{}/{}': devices will be offered it again.", r.s("label"), s.app, s.deployment_name);
    }
    Ok(())
}
pub fn halt(s: &Sel) -> Result<()> { set_disabled(s, true) }
pub fn resume(s: &Sel) -> Result<()> { set_disabled(s, false) }

pub fn release_rm(s: &Sel, yes: bool) -> Result<()> {
    let res = get_adoption(&s.app, &s.deployment_name, s.active_days)?;
    if s.label.is_none() { bail!("Pass the release to delete with -l/--label (e.g. -l v3)."); }
    let r = pick_release(&res, &s.label)?;
    let warn = if r.i("running") != 0 { format!(" {} active device(s) currently run it.", r.i("running")) } else { String::new() };
    if !yes && !confirm(&format!("Delete release {} of '{}/{}'?{} (y/N) ", r.s("label"), s.app, s.deployment_name, warn)) {
        println!("Aborted.");
        return Ok(());
    }
    Api::new(None, None)?.call("DELETE", &format!("/apps/{}/deployments/{}/release/{}", q(&s.app), q(&s.deployment_name), q(&r.s("label"))), None)?;
    println!("Deleted release {} of '{}/{}' (its stored package is removed unless another release uses it).", r.s("label"), s.app, s.deployment_name);
    Ok(())
}

pub fn expiry(run: bool, dry_run: bool) -> Result<()> {
    let api = Api::new(None, None)?;
    if run || dry_run {
        let res = api.call_t("POST", &format!("/expiry/run?dryRun={}", if dry_run { "true" } else { "false" }), None, 120)?;
        if !res.b("enabled") { println!("Expiry is disabled on the server (CPUSH_RELEASE_EXPIRY_DAYS=0)."); return Ok(()); }
        println!("{}: countdown {} day(s), a device counts as using a release if seen in the last {} day(s).",
                 if dry_run { "DRY RUN (nothing changed)" } else { "Sweep done" }, res.i("expiryDays"), res.i("activeDays"));
        let actions = res.arr("actions");
        if actions.is_empty() {
            println!("Nothing to do.");
        } else {
            let rows: Vec<Vec<String>> = actions.iter().map(|x| {
                let verb = match x.s("action").as_str() {
                    "mark" => format!("start {}d countdown", res.i("expiryDays")),
                    "delete" => "delete (countdown over)".into(),
                    "clear" => "cancel countdown (in use again)".into(),
                    o => o.to_string(),
                };
                vec![format!("{} {}", x.s("deployment"), x.s("label")), x.s("appVersion"), verb]
            }).collect();
            table(&["Release", "Target", "Action"], &rows);
        }
        for x in res.arr("skipped") { println!("Skipped {}: {}.", x.s("deployment"), x.s("reason")); }
        return Ok(());
    }
    let res = api.call("GET", "/expiry", None)?;
    if res.i("expiryDays") == 0 { println!("Expiry is disabled on the server (CPUSH_RELEASE_EXPIRY_DAYS=0)."); }
    let rels = res.arr("releases");
    if rels.is_empty() {
        println!("No release is counting down or pinned. (Preview what the next sweep would do: cpush expiry --dry-run)");
        return Ok(());
    }
    let rows: Vec<Vec<String>> = rels.iter().map(|r| vec![
        format!("{}/{} {}", r.s("app"), r.s("deployment"), r.s("label")), r.s("appVersion"),
        if r.b("keep") { "Pinned (never expires)".into() } else { format!("Deleted in {} day(s) ({})", r.i("daysLeft"), fmt_time(r.i("expiresAt"))) }]).collect();
    table(&["Release", "Target Binary", "Status"], &rows);
    Ok(())
}

pub fn keep(s: &Sel, off: bool) -> Result<()> {
    let r = get_adoption(&s.app, &s.deployment_name, s.active_days)?;
    let rel = pick_release(&r, &s.label)?;
    Api::new(None, None)?.call("PATCH", &format!("/apps/{}/deployments/{}/release", q(&s.app), q(&s.deployment_name)), Some(json!({"label": rel.s("label"), "keep": !off})))?;
    println!("Release {} of '{}/{}' is {}.", rel.s("label"), s.app, s.deployment_name,
             if off { "no longer pinned; it can expire again" } else { "pinned: it will never be expired automatically" });
    Ok(())
}

fn parse_since(s: &str) -> Result<i64> {
    let re = regex::Regex::new(r"^(\d+)\s*([smhdw])$").unwrap();
    let t = s.trim().to_lowercase();
    let Some(c) = re.captures(&t) else { bail!("--since must look like 30m, 24h, 7d or 2w") };
    let mult = match &c[2] { "s" => 1, "m" => 60, "h" => 3600, "d" => 86400, _ => 604800 };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs() as i64;
    Ok(now - c[1].parse::<i64>()? * mult)
}

pub struct AuditOpts { pub limit: i64, pub event: Option<String>, pub app: Option<String>, pub actor: Option<String>, pub client: Option<String>, pub since: Option<String>, pub json: bool }

pub fn audit(o: &AuditOpts) -> Result<()> {
    let mut path = format!("/audit?limit={}", o.limit);
    for (k, v) in [("event", &o.event), ("app", &o.app), ("actor", &o.actor), ("client_id", &o.client)] {
        if let Some(v) = v { path.push_str(&format!("&{}={}", k, q(v))); }
    }
    if let Some(s) = &o.since { path.push_str(&format!("&since={}", parse_since(s)?)); }
    let rows = Api::new(None, None)?.call("GET", &path, None)?;
    if o.json { println!("{}", serde_json::to_string_pretty(&rows)?); return Ok(()); }
    let rows = rows.as_array().cloned().unwrap_or_default();
    if rows.is_empty() { println!("No matching events."); return Ok(()); }
    let dash = |s: String| if s.is_empty() { "-".to_string() } else { s };
    let mut out = vec![];
    for r in &rows {
        let who = if !r.s("actor").is_empty() { r.s("actor") } else if !r.s("client_id").is_empty() { format!("client {}", r.s("client_id").chars().take(8).collect::<String>()) } else { "-".into() };
        let place = [r.s("city"), r.s("country")].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", ");
        let where_ = format!("{}{}", dash(r.s("ip")), if place.is_empty() { String::new() } else { format!(" ({})", place) });
        let mut target = [r.s("app"), r.s("deployment")].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join("/");
        if !r.s("label").is_empty() { target.push_str(&format!(" {}", r.s("label"))); }
        let mut text = match r["detail"].as_object() {
            Some(d) => d.iter().map(|(k, v)| format!("{}={}", k, match v { Value::String(s) => s.clone(), Value::Bool(true) => "True".into(), Value::Bool(false) => "False".into(), Value::Null => "None".into(), o => o.to_string() })).collect::<Vec<_>>().join(" "),
            None => String::new(),
        };
        if r.s("event").starts_with("client.") && !r.s("user_agent").is_empty() {
            text.push_str(&format!(" ua={}", r.s("user_agent").chars().take(28).collect::<String>()));
        }
        out.push(vec![fmt_time(r.i("ts")), r.s("event"), who, where_, dash(target), text.chars().take(80).collect()]);
    }
    table(&["Time", "Event", "Who", "From", "Target", "Detail"], &out);
    Ok(())
}
