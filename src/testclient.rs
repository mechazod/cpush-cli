//! `cpush test-client`: behaves like the React Native CodePush SDK against your server.

use crate::core::*;
use crate::util::*;
use serde_json::{json, Value};
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const UA: &str = concat!("cpush-test-client/", env!("CARGO_PKG_VERSION"));

#[derive(Default, Debug, Clone)]
pub struct TcResult { pub offered: Option<String>, pub hash: Option<String>, pub mandatory: bool }

pub struct TcOpts {
    pub server: String,
    pub key: String,
    pub app_version: String,
    pub client_id: Option<String>,
    pub current_hash: Option<String>,
    pub current_label: Option<String>,
    pub out_dir: Option<String>,
    pub report: bool,
    pub simulate_failure: bool,
}

fn hint(status: u16) -> Option<&'static str> {
    match status {
        404 => Some("unknown deployment key: copy it from `cpush deployment ls <app> -k`"),
        400 => Some("the server rejected appVersion (use a plain version like 1.0.0)"),
        503 => Some("the server is not ready: open <server>/readyz, or run `cpush-server --doctor`"),
        502 => Some("the server cannot reach its storage/database: check the server logs"),
        _ => None,
    }
}

fn host(url: &str) -> String {
    match reqwest::Url::parse(url) {
        Ok(u) => {
            let netloc = format!("{}{}", u.host_str().unwrap_or(""), u.port().map(|p| format!(":{}", p)).unwrap_or_default());
            format!("{}{}", netloc, u.path().chars().take(40).collect::<String>())
        }
        Err(_) => url.to_string(),
    }
}

struct Steps<'a> { failed: Vec<String>, w: &'a mut dyn Write }
impl Steps<'_> {
    fn ok(&mut self, m: &str) { let _ = writeln!(self.w, "  ok    {}", m); }
    fn info(&mut self, m: &str) { let _ = writeln!(self.w, "        {}", m); }
    fn fail(&mut self, step: &str, m: &str, hint: Option<&str>) {
        self.failed.push(step.to_string());
        let _ = writeln!(self.w, "  FAIL  {}: {}", step, m);
        if let Some(h) = hint { let _ = writeln!(self.w, "        -> {}", h); }
    }
}

/// Returns 0 (PASS) or 1 (FAIL) plus what was offered.
pub fn run(o: &TcOpts, w: &mut dyn Write) -> (i32, TcResult) {
    let mut res = TcResult::default();
    let code = run_inner(o, w, &mut res);
    (code, res)
}

fn run_inner(o: &TcOpts, w: &mut dyn Write, result: &mut TcResult) -> i32 {
    let server = o.server.trim_end_matches('/').to_string();
    let client_id = o.client_id.clone().unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let hops: Arc<Mutex<Vec<(u16, String)>>> = Arc::new(Mutex::new(vec![]));
    let hops2 = hops.clone();
    let policy = reqwest::redirect::Policy::custom(move |a| {
        hops2.lock().unwrap().push((a.status().as_u16(), a.url().to_string()));
        if a.previous().len() >= 10 { a.error("too many redirects") } else { a.follow() }
    });
    let client = match reqwest::blocking::Client::builder().user_agent(UA).redirect(policy).timeout(Duration::from_secs(60)).build() {
        Ok(c) => c,
        Err(e) => { let _ = writeln!(w, "cannot build HTTP client: {}", e); return 1; }
    };
    let mut s = Steps { failed: vec![], w };
    let _ = writeln!(s.w, "Test client for {}", server);
    let _ = writeln!(s.w, "  deployment key {}...  appVersion {}  client id {}", o.key.chars().take(4).collect::<String>(), o.app_version, client_id);

    // 1. update check
    let _ = writeln!(s.w, "\n1. Update check (GET /updateCheck)");
    let mut params: Vec<(&str, String)> = vec![("deploymentKey", o.key.clone()), ("appVersion", o.app_version.clone()), ("clientUniqueId", client_id.clone())];
    if let Some(h) = &o.current_hash { params.push(("packageHash", h.clone())); }
    if let Some(l) = &o.current_label { params.push(("label", l.clone())); }
    let t = Instant::now();
    let r = match client.get(format!("{}/updateCheck", server)).query(&params).send() {
        Ok(r) => r,
        Err(e) => { s.fail("update check", &format!("cannot reach server: {}", e), Some("check the URL and your network")); return 1; }
    };
    let ms = t.elapsed().as_millis();
    let rid = r.headers().get("x-cpush-request-id").and_then(|v| v.to_str().ok()).unwrap_or("-").to_string();
    let status = r.status().as_u16();
    let text = r.text().unwrap_or_default();
    if status != 200 {
        s.fail("update check", &format!("HTTP {}: {} (request id {})", status, text.chars().take(200).collect::<String>(), rid), hint(status));
        return 1;
    }
    let info = serde_json::from_str::<Value>(&text).unwrap_or(Value::Null)["updateInfo"].clone();
    let offered = info.b("isAvailable");
    result.offered = if offered { Some(info.s("label")) } else { None };
    result.hash = if offered { Some(info.s("packageHash")) } else { None };
    result.mandatory = offered && info.b("isMandatory");
    s.ok(&format!("HTTP 200 in {} ms (request id {})", ms, rid));
    if !offered {
        let reason = if info.b("updateAppVersion") { format!("binary {} is too old for the latest release", o.app_version) }
            else if info.b("shouldRunBinaryVersion") { "running the binary bundle is recommended".to_string() }
            else { format!("no release matches appVersion {} (or the client is already up to date)", o.app_version) };
        s.ok(&format!("no update offered: {}", reason));
        let _ = writeln!(s.w, "\nResult: PASS (nothing to download)");
        return 0;
    }
    let size_s = info["packageSize"].as_i64().map(|n| n.to_string()).unwrap_or("None".into());
    s.ok(&format!("update offered: {}{}, {} bytes, hash {}...", info.s("label"), if info.b("isMandatory") { " (mandatory)" } else { "" }, size_s, info.s("packageHash").chars().take(12).collect::<String>()));
    if !info.s("description").is_empty() { s.info(&format!("description: {}", info.s("description"))); }

    // 2. download
    let _ = writeln!(s.w, "\n2. Download package (follows redirects like the SDK)");
    let url = info.s("downloadURL");
    if !url.starts_with("https://") && !url.contains("localhost") && !url.contains("127.0.0.1") {
        s.fail("download URL", "not https: iOS (ATS) and Android 9+ block cleartext HTTP", Some("set CPUSH_PUBLIC_URL to the https URL"));
    }
    hops.lock().unwrap().clear();
    let t = Instant::now();
    let d = match client.get(&url).send() {
        Ok(d) => d,
        Err(e) => { s.fail("download", &format!("request failed: {}", e), None); return 1; }
    };
    let (dstatus, final_url) = (d.status().as_u16(), d.url().to_string());
    let drid = d.headers().get("x-cpush-request-id").and_then(|v| v.to_str().ok()).unwrap_or("-").to_string();
    let body = match d.bytes() {
        Ok(b) => b,
        Err(e) => { s.fail("download", &format!("request failed: {}", e), None); return 1; }
    };
    for (code, u) in hops.lock().unwrap().clone() { s.info(&format!("{} redirect -> {}", code, host(&u))); }
    if dstatus != 200 {
        s.fail("download", &format!("HTTP {} from {} (request id {})", dstatus, host(&final_url), drid), hint(dstatus));
        return 1;
    }
    let netloc = reqwest::Url::parse(&final_url).ok().map(|u| format!("{}{}", u.host_str().unwrap_or(""), u.port().map(|p| format!(":{}", p)).unwrap_or_default())).unwrap_or_default();
    s.ok(&format!("HTTP 200, {} bytes in {} ms from {}", body.len(), t.elapsed().as_millis(), netloc));
    match info["packageSize"].as_i64() {
        Some(n) if n != 0 && n != body.len() as i64 => s.fail("size", &format!("downloaded {} bytes but updateCheck said {}", body.len(), n), None),
        _ => s.ok("size matches updateCheck"),
    }

    // 3. verify
    let _ = writeln!(s.w, "\n3. Verify package");
    let mut zf = match zip::ZipArchive::new(std::io::Cursor::new(body.to_vec())) {
        Ok(z) => z,
        Err(e) => { s.fail("package", &e.to_string(), None); return 1; }
    };
    let n_files = (0..zf.len()).filter(|&i| zf.by_index_raw(i).map(|e| !e.is_dir()).unwrap_or(false)).count();
    s.ok(&format!("valid zip with {} file(s)", n_files));
    let mut listing: Vec<(u64, String)> = vec![];
    for i in 0..zf.len() {
        if listing.len() >= 8 { break; }
        if let Ok(e) = zf.by_index_raw(i) { if !e.is_dir() { listing.push((e.size(), e.name().to_string())); } }
    }
    for (sz, name) in listing { s.info(&format!("{:>8}  {}", sz, name)); }
    match package_hash(&mut zf, &Limits::from_env()) {
        Ok(got) => {
            if got == info.s("packageHash") { s.ok("package hash matches the one from updateCheck"); }
            else { s.fail("package hash", &format!("computed {}... but server said {}...", &got[..12], info.s("packageHash").chars().take(12).collect::<String>()), None); }
        }
        Err(e) => { s.fail("package", &e.to_string(), None); return 1; }
    }
    if let Some(dir) = &o.out_dir {
        // names were validated by package_hash (no absolute paths, no "..", no symlinks)
        let base = match std::fs::create_dir_all(dir).and_then(|_| std::fs::canonicalize(dir)) { Ok(b) => b, Err(e) => { s.fail("package", &e.to_string(), None); return 1; } };
        for i in 0..zf.len() {
            let mut e = match zf.by_index(i) { Ok(e) => e, Err(err) => { s.fail("package", &err.to_string(), None); return 1; } };
            let dest = base.join(e.name());
            if e.is_dir() { let _ = std::fs::create_dir_all(&dest); continue; }
            if let Some(p) = dest.parent() { let _ = std::fs::create_dir_all(p); }
            if let Err(err) = std::fs::File::create(&dest).and_then(|mut f| std::io::copy(&mut e, &mut f)) { s.fail("package", &err.to_string(), None); return 1; }
        }
        s.ok(&format!("extracted to {}", base.display()));
    }

    // 4. status reports
    if o.report {
        let _ = writeln!(s.w, "\n4. Status reports (what the SDK sends after install)");
        let reports = [
            ("/reportStatus/download", json!({"deploymentKey": o.key, "label": info.s("label"), "clientUniqueId": client_id})),
            ("/reportStatus/deploy", json!({"deploymentKey": o.key, "label": info.s("label"), "appVersion": o.app_version, "clientUniqueId": client_id,
                "status": if o.simulate_failure { "DeploymentFailed" } else { "DeploymentSucceeded" }})),
        ];
        for (path, payload) in reports {
            match client.post(format!("{}{}", server, path)).json(&payload).send() {
                Ok(rr) => {
                    let st = rr.status().as_u16();
                    let msg = format!("POST {} -> HTTP {}{}", path, st, if o.simulate_failure && path.contains("deploy") { " (simulated failure)" } else { "" });
                    if st == 200 { s.ok(&msg) } else { s.fail(path, &msg, None) }
                }
                Err(e) => s.fail(path, &e.to_string(), None),
            }
        }
    } else {
        let _ = writeln!(s.w, "\n4. Status reports skipped (--no-report)");
    }

    // 5. re-check
    if !o.simulate_failure {
        let _ = writeln!(s.w, "\n5. Re-check as the updated client (should be up to date)");
        params.retain(|(k, _)| *k != "packageHash" && *k != "label");
        params.push(("packageHash", info.s("packageHash")));
        params.push(("label", info.s("label")));
        match client.get(format!("{}/updateCheck", server)).query(&params).send() {
            Ok(r2) => {
                let st = r2.status().as_u16();
                let again = r2.json::<Value>().unwrap_or(Value::Null)["updateInfo"].clone();
                if st == 200 && !again.b("isAvailable") { s.ok("server says this client is up to date"); }
                else { s.fail("re-check", &format!("still offered {} after installing {}", again.s("label"), info.s("label")), None); }
            }
            Err(e) => s.fail("re-check", &e.to_string(), None),
        }
    }
    let failed = s.failed.clone();
    let _ = writeln!(s.w, "\nResult: {}", if failed.is_empty() { "PASS".to_string() } else { format!("FAIL ({})", failed.join(", ")) });
    let _ = writeln!(s.w, "Trace this client on the server:  cpush audit --client {}", client_id);
    if failed.is_empty() { 0 } else { 1 }
}
