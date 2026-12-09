//! `cpush status` and `cpush smoke-test`.

use crate::release::{build_zip, upload_release, ReleaseOpts};
use crate::testclient::{self, TcOpts};
use crate::util::*;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::process::Command;
use std::time::Duration;

fn git(cwd: &str, args: &[&str]) -> Option<String> {
    let o = Command::new("git").args(args).current_dir(cwd).output().ok()?;
    if o.status.success() { Some(String::from_utf8_lossy(&o.stdout).trim().to_string()) } else { None }
}

fn same_commit(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    a.len() >= 7 && b.len() >= 7 && (a.starts_with(&b) || b.starts_with(&a))
}

fn resolve_server(arg: &Option<String>) -> Result<(String, Value)> {
    let cfg = load_config();
    let server = arg.clone().or_else(|| std::env::var("CPUSH_SERVER").ok().filter(|v| !v.is_empty())).or_else(|| cfg["server"].as_str().map(String::from)).unwrap_or_default();
    if server.is_empty() { bail!("No server: pass --server or run `cpush login` first."); }
    Ok((server.trim_end_matches('/').to_string(), cfg))
}

pub fn status(server: Option<String>, access_key: Option<String>, repo: &str, expect: Option<String>) -> Result<()> {
    let (server, cfg) = resolve_server(&server)?;
    let client = reqwest::blocking::Client::builder().user_agent(user_agent()).build()?;
    let mut problems: Vec<String> = vec![];
    println!("Server        {}", server);
    let h = client.get(format!("{}/healthz", server)).timeout(Duration::from_secs(30)).send();
    let r = client.get(format!("{}/readyz", server)).timeout(Duration::from_secs(60)).send();
    let (h, r) = match (h, r) { (Ok(h), Ok(r)) => (h, r), (Err(e), _) | (_, Err(e)) => bail!("Cannot reach {}: {}", server, e) };
    let (hs, hct) = (h.status().as_u16(), h.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string());
    let health: Value = h.json().unwrap_or(Value::Null);
    if hs != 200 || !health.is_object() || health.get("ok").is_none() {
        let blocked = hs == 401 || hs == 403 || hct.contains("text/html");
        bail!("{}/healthz answered HTTP {}, which is not a cpush server.{}", server, hs, if blocked { " Vercel Deployment Protection may be blocking anonymous requests." } else { "" });
    }
    let rs = r.status().as_u16();
    let ready: Value = r.json().unwrap_or(Value::Null);
    if rs == 200 && ready.b("ready") {
        println!("Ready         yes (database: {}, storage: {})", ready.s("database"), ready.s("storage"));
    } else {
        let m = if ready["message"].is_string() { ready.s("message") } else { format!("HTTP {}", rs) };
        println!("Ready         NO: {}", m);
        problems.push("server is not ready".into());
    }
    println!("Version       {}", if health["version"].is_string() { health.s("version") } else { "?".into() });

    let mut deployed = Some(health.s("commit")).filter(|s| !s.is_empty());
    let mut detail: Option<Value> = None;
    let key = access_key.or_else(|| std::env::var("CPUSH_ACCESS_KEY").ok().filter(|v| !v.is_empty())).or_else(|| cfg["accessKey"].as_str().map(String::from));
    if let Some(key) = key {
        match client.get(format!("{}/api/status", server)).header("Authorization", format!("Bearer {}", key)).timeout(Duration::from_secs(60)).send() {
            Ok(d) if d.status().as_u16() == 200 => detail = d.json().ok(),
            Ok(d) if d.status().as_u16() == 401 => println!("Details       access key rejected (run `cpush login` again)"),
            Ok(d) => println!("Details       unavailable (HTTP {})", d.status().as_u16()),
            Err(e) => println!("Details       unavailable ({})", e),
        }
    }
    if let Some(d) = &detail { if !d.s("commitFull").is_empty() { deployed = Some(d.s("commitFull")); } }
    if let Some(dep) = &deployed {
        let src = detail.as_ref().map(|d| d.s("commitSource")).unwrap_or_default();
        println!("Commit        {}{}", dep, if src.is_empty() { String::new() } else { format!("  (source: {})", src) });
        if let Some(d) = &detail {
            if !d.s("branch").is_empty() {
                println!("Branch        {}{}", d.s("branch"), if d.s("commitMessage").is_empty() { String::new() } else { format!("  \"{}\"", d.s("commitMessage")) });
            }
            if d.b("stampDirty") { println!("              note: stamped from a working tree WITH uncommitted changes"); }
        }
    } else {
        println!("Commit        unknown: this deployment has no Git metadata");
        println!("              -> enable 'System Environment Variables' in the Vercel project settings, or run");
        println!("                 scripts/stamp_build.py before `vercel deploy`, or set CPUSH_COMMIT");
    }
    if let Some(d) = &detail {
        let dash = |s: String| if s.is_empty() { "-".to_string() } else { s };
        println!("Deployment    {}  env={}  region={}", dash(d.s("deploymentId")), dash(d.s("environment")), dash(d.s("region")));
        let c = &d["counts"];
        println!("Data          {} apps, {} deployments, {} releases, {} audit events  (this instance up {}s)", c.i("apps"), c.i("deployments"), c.i("releases"), c.i("audit_log"), d.i("uptimeSeconds"));
    }

    let repo = std::fs::canonicalize(repo).map(|p| p.display().to_string()).unwrap_or_else(|_| repo.to_string());
    let head = git(&repo, &["rev-parse", "HEAD"]);
    if let (Some(head), Some(dep)) = (&head, &deployed) {
        if same_commit(dep, head) {
            println!("Local HEAD    {}  MATCHES the deployed commit", head);
        } else {
            let mut note = String::new();
            if let Some(lr) = git(&repo, &["rev-list", "--left-right", "--count", &format!("{}...HEAD", dep)]) {
                let p: Vec<&str> = lr.split_whitespace().collect();
                if p.len() == 2 { note = format!(" (local is {} commit(s) ahead of and {} behind the deployed one)", p[1], p[0]); }
            }
            println!("Local HEAD    {}  DIFFERS from the deployed commit{}", head, note);
        }
    }
    if let Some(head) = &head {
        if git(&repo, &["status", "--porcelain"]).map(|s| !s.is_empty()).unwrap_or(false) {
            println!("              note: uncommitted changes in your working tree are not in any deployed commit");
        }
        if git(&repo, &["branch", "-r", "--contains", head]).as_deref() == Some("") {
            println!("              note: local HEAD is not on any remote branch: push it, Vercel deploys from Git");
        }
    }
    if let Some(e) = expect {
        let want = if e.eq_ignore_ascii_case("HEAD") { head.clone() } else { Some(e) };
        let Some(want) = want else { bail!("--expect HEAD needs a git repository (see --repo).") };
        match &deployed {
            None => problems.push("deployed commit is unknown".into()),
            Some(dep) if !same_commit(dep, &want) => problems.push(format!("deployed commit {} is not the expected {}", dep.chars().take(12).collect::<String>(), want.chars().take(12).collect::<String>())),
            _ => {}
        }
    }
    println!("\n{}", if problems.is_empty() { "OK".to_string() } else { format!("PROBLEMS: {}", problems.join("; ")) });
    if !problems.is_empty() { std::process::exit(1); }
    Ok(())
}

// ---------------------------------------------------------------- smoke test
pub fn smoke_test(server: Option<String>, keep: bool, ver: String) -> Result<()> {
    let api = Api::new(server.as_deref(), None)?;
    let server = api.server.clone();
    let run_id: String = uuid::Uuid::new_v4().simple().to_string().chars().take(6).collect();
    let app = format!("cpush-smoke-{}", run_id);
    let work = tempfile::Builder::new().prefix("cpush-smoke-").tempdir()?;
    let mut results: Vec<bool> = vec![];
    let mut created = false;

    let mut step = |name: &str, ok: bool, detail: &str| -> bool {
        results.push(ok);
        println!("  {}  {}", if ok { "PASS" } else { "FAIL" }, name);
        if !ok && !detail.trim().is_empty() {
            let d = detail.trim().replace('\n', "\n        ");
            let tail: String = d.chars().rev().take(900).collect::<Vec<_>>().into_iter().rev().collect();
            println!("        {}", tail);
        }
        ok
    };
    let bundle = |tag: &str| -> Result<std::path::PathBuf> {
        let d = work.path().join(tag).join("CodePush");
        std::fs::create_dir_all(&d)?;
        std::fs::write(d.join("main.jsbundle"), format!("console.log('cpush smoke {} {}');\n", run_id, tag))?;
        let z = work.path().join(format!("{}.zip", tag));
        build_zip(&work.path().join(tag), &z)?;
        Ok(z)
    };
    let push = |tag: &str, mandatory: bool| -> Result<Value> {
        let o = ReleaseOpts { deployment_name: "Staging".into(), description: Some(format!("smoke test {}", tag)), mandatory, disabled: false, rollout: None, private_key: None };
        upload_release(&api, &app, "Staging", &bundle(tag)?, &ver, &o, true)
    };
    let device = |key: &str, cid: &str, hash: Option<&str>, label: Option<&str>| {
        let mut buf: Vec<u8> = vec![];
        let (code, res) = testclient::run(&TcOpts { server: server.clone(), key: key.into(), app_version: ver.clone(), client_id: Some(cid.into()),
            current_hash: hash.map(String::from), current_label: label.map(String::from), out_dir: None, report: true, simulate_failure: false }, &mut buf);
        (code, res, String::from_utf8_lossy(&buf).to_string())
    };

    println!("Smoke test against {}  (throwaway app '{}', binary version {})\n", server, app, ver);
    let outcome: Result<()> = (|| {
        let ready = reqwest::blocking::Client::builder().user_agent(user_agent()).timeout(Duration::from_secs(60)).build()?.get(format!("{}/readyz", server)).send();
        match ready {
            Ok(rr) => {
                let st = rr.status().as_u16();
                let text = rr.text().unwrap_or_default();
                let ok = st == 200 && serde_json::from_str::<Value>(&text).map(|v| v.b("ready")).unwrap_or(false);
                if !step("server is ready (/readyz)", ok, &text.chars().take(400).collect::<String>()) { return Ok(()); }
            }
            Err(e) => { step("server is ready (/readyz)", false, &e.to_string()); return Ok(()); }
        }
        let who = api.call("GET", "/me", None)?.s("name");
        step(&format!("access key accepted (signed in as '{}')", who), true, "");
        let created_app = api.call("POST", "/apps", Some(json!({"name": app})))?;
        created = true;
        let key_of = |n: &str| created_app.arr("deployments").iter().find(|d| d.s("name") == n).map(|d| d.s("key")).unwrap_or_default();
        let (staging, production) = (key_of("Staging"), key_of("Production"));
        step("throwaway app created with Staging + Production keys", !staging.is_empty() && !production.is_empty() && created_app.arr("deployments").len() == 2, "");

        let r1 = push("v1", false)?;
        step("push update v1 (signed direct upload to storage)", r1.s("label") == "v1", &r1.to_string());
        let ca = format!("smoke-{}-A", run_id);
        let (code, res, out) = device(&staging, &ca, None, None);
        step("new device A connects, is offered v1, downloads, verifies and reports", code == 0 && res.offered.as_deref() == Some("v1") && res.hash.as_deref() == Some(&r1.s("packageHash")), &out);

        let r2 = push("v2", true)?;
        step("push update v2 (mandatory)", r2.s("label") == "v2", &r2.to_string());
        let (code, res, out) = device(&staging, &ca, Some(&r1.s("packageHash")), Some("v1"));
        step("device A (running v1) is offered v2 as mandatory and installs it", code == 0 && res.offered.as_deref() == Some("v2") && res.mandatory && res.hash.as_deref() == Some(&r2.s("packageHash")), &out);
        let (code, res, out) = device(&staging, &format!("smoke-{}-B", run_id), None, None);
        step("brand-new device B goes straight to v2", code == 0 && res.offered.as_deref() == Some("v2"), &out);

        api.call("POST", &format!("/apps/{}/deployments/Staging/promote/Production", q(&app)), Some(json!({})))?;
        let (code, res, out) = device(&production, &format!("smoke-{}-C", run_id), None, None);
        step("promote Staging -> Production: a production device gets the v2 package", code == 0 && res.hash.as_deref() == Some(&r2.s("packageHash")), &out);

        let rb = api.call("POST", &format!("/apps/{}/deployments/Staging/rollback", q(&app)), Some(json!({})))?;
        let (code, res, out) = device(&staging, &ca, Some(&r2.s("packageHash")), Some("v2"));
        step("roll back Staging: device A on v2 is moved back to v1's package", code == 0 && res.offered.as_deref() == Some(rb.s("label").as_str()) && res.hash.as_deref() == Some(&r1.s("packageHash")), &out);

        let ev = api.call("GET", &format!("/audit?client_id={}&limit=200", q(&ca)), None)?;
        let events: Vec<String> = ev.as_array().cloned().unwrap_or_default().iter().map(|e| e.s("event")).collect();
        step("audit trail has device A's download report and installs", events.iter().any(|e| e == "client.report_download") && events.iter().any(|e| e == "client.install"), &format!("{:?}", events));
        let dl = api.call("GET", &format!("/audit?event=client.download&app={}&limit=200", q(&app)), None)?;
        let dl = dl.as_array().cloned().unwrap_or_default();
        step(&format!("audit trail recorded {} package download(s) with IP/user agent", dl.len()), dl.len() >= 5 && dl.iter().all(|e| !e.s("ip").is_empty() && !e.s("user_agent").is_empty()), &dl.first().map(|x| x.to_string()).unwrap_or_default());
        Ok(())
    })();
    if let Err(e) = outcome { step("unexpected API error", false, &e.to_string()); }
    if created && !keep {
        match api.call("DELETE", &format!("/apps/{}", q(&app)), None) {
            Ok(_) => println!("\nRemoved the throwaway app '{}' and its stored packages.", app),
            Err(e) => println!("\nCould not remove the throwaway app: {}\n  remove it with: cpush app rm {} -y", e, app),
        }
    } else if created {
        println!("\nKept the throwaway app '{}' (remove with: cpush app rm {} -y).", app, app);
    }
    let passed = results.iter().filter(|r| **r).count();
    println!("\nResult: {} ({}/{} steps passed)", if passed == results.len() { "PASS" } else { "FAIL" }, passed, results.len());
    println!("See who did what:  cpush audit --app {}", app);
    if passed != results.len() { std::process::exit(1); }
    let _ = anyhow!("");
    Ok(())
}

pub fn test_client(app: Option<String>, dep: String, key: Option<String>, server: Option<String>, app_version: String, client_id: Option<String>,
                   current_hash: Option<String>, current_label: Option<String>, out: Option<String>, no_report: bool, simulate_failure: bool) -> Result<()> {
    let (server, _) = resolve_server(&server)?;
    let key = match key {
        Some(k) => k,
        None => {
            let Some(app) = app else { bail!("Pass an app name (to look up its deployment key) or --key <deployment key>.") };
            let k = Api::new(None, None)?.call("GET", &format!("/apps/{}/deployments/{}", q(&app), q(&dep)), None)?.s("key");
            println!("Using the {}/{} deployment key.", app, dep);
            k
        }
    };
    let (code, _) = testclient::run(&TcOpts { server, key, app_version, client_id, current_hash, current_label, out_dir: out, report: !no_report, simulate_failure }, &mut std::io::stdout());
    std::process::exit(code);
}
