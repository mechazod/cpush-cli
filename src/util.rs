//! Config, HTTP client for the management API, and output helpers (same formats as the Python CLI).

use anyhow::{anyhow, bail, Result};
use reqwest::blocking::{Client, RequestBuilder};
use serde_json::Value;
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn system_name() -> &'static str {
    match std::env::consts::OS {
        "linux" => "Linux",
        "macos" => "Darwin",
        "windows" => "Windows",
        other => other,
    }
}

pub fn user_agent() -> String { format!("cpush-cli/{} ({})", VERSION, system_name()) }

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

pub fn config_path() -> PathBuf {
    match std::env::var("CPUSH_CONFIG") {
        Ok(p) if !p.is_empty() => {
            if let Some(rest) = p.strip_prefix("~/") { home_dir().join(rest) } else { PathBuf::from(p) }
        }
        _ => home_dir().join(".cpush").join("config.json"),
    }
}

pub fn load_config() -> Value {
    std::fs::read_to_string(config_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null)
}

pub fn save_config(cfg: &Value) -> Result<()> {
    let p = config_path();
    if let Some(d) = p.parent() { std::fs::create_dir_all(d)?; }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    { use std::os::unix::fs::OpenOptionsExt; opts.mode(0o600); }
    let mut f = opts.open(&p)?;
    f.write_all(serde_json::to_string_pretty(cfg)?.as_bytes())?;
    Ok(())
}

pub fn q(s: &str) -> String { urlencoding::encode(s).into_owned() }

fn machine() -> String {
    let user = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_else(|_| "unknown".into());
    let host = hostname::get().ok().and_then(|h| h.into_string().ok()).unwrap_or_else(|| "unknown".into());
    format!("{}@{}", user, host)
}

// ---------------------------------------------------------------- JSON access helpers
pub trait J {
    fn s(&self, k: &str) -> String;
    fn i(&self, k: &str) -> i64;
    fn f(&self, k: &str) -> Option<f64>;
    fn b(&self, k: &str) -> bool;
    fn arr(&self, k: &str) -> Vec<Value>;
}
impl J for Value {
    fn s(&self, k: &str) -> String {
        match &self[k] { Value::String(s) => s.clone(), Value::Null => String::new(), v => v.to_string() }
    }
    fn i(&self, k: &str) -> i64 { self[k].as_i64().or_else(|| self[k].as_f64().map(|f| f as i64)).unwrap_or(0) }
    fn f(&self, k: &str) -> Option<f64> { self[k].as_f64() }
    fn b(&self, k: &str) -> bool { self[k].as_bool().unwrap_or(false) }
    fn arr(&self, k: &str) -> Vec<Value> { self[k].as_array().cloned().unwrap_or_default() }
}

// ---------------------------------------------------------------- API client
pub struct Api {
    pub server: String,
    key: String,
}

impl Api {
    pub fn new(server: Option<&str>, key: Option<&str>) -> Result<Api> {
        let cfg = load_config();
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let server = server
            .map(String::from)
            .or_else(|| env("CPUSH_SERVER"))
            .or_else(|| cfg["server"].as_str().map(String::from))
            .unwrap_or_default();
        let key = key
            .map(String::from)
            .or_else(|| env("CPUSH_ACCESS_KEY"))
            .or_else(|| cfg["accessKey"].as_str().map(String::from))
            .unwrap_or_default();
        if server.is_empty() || key.is_empty() {
            bail!("Not logged in. Run: cpush login <server-url> --access-key <key>");
        }
        Ok(Api { server: server.trim_end_matches('/').to_string(), key })
    }

    pub fn builder(&self, method: &str, path: &str, timeout: u64) -> Result<RequestBuilder> {
        let m = reqwest::Method::from_bytes(method.as_bytes())?;
        Ok(Client::builder().timeout(Duration::from_secs(timeout)).build()?
            .request(m, format!("{}/api{}", self.server, path))
            .header("Authorization", format!("Bearer {}", self.key))
            .header("User-Agent", user_agent())
            .header("X-Cpush-Machine", machine()))
    }

    pub fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> { self.call_t(method, path, body, 60) }

    pub fn call_t(&self, method: &str, path: &str, body: Option<Value>, timeout: u64) -> Result<Value> {
        let mut rb = self.builder(method, path, timeout)?;
        if let Some(b) = body { rb = rb.json(&b); }
        self.send(rb)
    }

    pub fn send(&self, rb: RequestBuilder) -> Result<Value> {
        let r = rb.send().map_err(|e| anyhow!("Cannot reach server {}: {}", self.server, e))?;
        let status = r.status();
        let rid = r.headers().get("x-cpush-request-id").and_then(|v| v.to_str().ok()).map(String::from);
        let text = r.text().unwrap_or_default();
        if status.as_u16() >= 400 {
            let mut detail = match serde_json::from_str::<Value>(&text) {
                Ok(v) => match v.get("detail") {
                    Some(Value::Array(a)) => a.iter().map(|d| d.get("msg").map(|m| m.as_str().map(String::from).unwrap_or(m.to_string())).unwrap_or(d.to_string())).collect::<Vec<_>>().join("; "),
                    Some(Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                    None => text.clone(),
                },
                Err(_) => text.chars().take(300).collect(),
            };
            if status.as_u16() >= 500 {
                detail = format!("{}  [request id: {}; see the server logs, or run `cpush-server --doctor`]", detail, rid.unwrap_or("-".into()));
            }
            bail!("[{}] {}", status.as_u16(), detail);
        }
        if text.is_empty() { Ok(Value::Null) } else { Ok(serde_json::from_str(&text)?) }
    }
}

// ---------------------------------------------------------------- output helpers
pub fn fmt_time(ts: i64) -> String {
    use chrono::TimeZone;
    if ts == 0 { return "-".into(); }
    chrono::Local.timestamp_opt(ts, 0).single().map(|d| d.format("%Y-%m-%d %H:%M").to_string()).unwrap_or("-".into())
}

pub fn fmt_size(n: i64) -> String {
    let mut n = n as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if n < 1024.0 || unit == "GB" {
            return if unit == "B" { format!("{} B", n as i64) } else { format!("{:.1} {}", n, unit) };
        }
        n /= 1024.0;
    }
    unreachable!()
}

/// Python's "%g" for percentages (6 significant digits, no trailing zeros).
pub fn fmt_g(v: f64) -> String {
    if v == 0.0 { return "0".into(); }
    let mag = v.abs().log10().floor() as i32;
    let decimals = (5 - mag).max(0) as usize;
    let s = format!("{:.*}", decimals, v);
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

pub fn pct(v: Option<f64>) -> String { v.map(|x| format!("{}%", fmt_g(x))).unwrap_or("-".into()) }

pub fn table(headers: &[&str], rows: &[Vec<String>]) {
    let cells: Vec<Vec<Vec<String>>> = rows.iter().map(|r| r.iter().map(|c| c.split('\n').map(String::from).collect()).collect()).collect();
    let widths: Vec<usize> = (0..headers.len())
        .map(|i| {
            let mut w = headers[i].chars().count();
            for r in &cells { for l in &r[i] { w = w.max(l.chars().count()); } }
            w
        })
        .collect();
    let sep = format!("+{}+", widths.iter().map(|w| "-".repeat(w + 2)).collect::<Vec<_>>().join("+"));
    let line = |cols: &[Vec<String>]| {
        let h = cols.iter().map(|c| c.len()).max().unwrap_or(1);
        for k in 0..h {
            let parts: Vec<String> = cols.iter().zip(&widths).map(|(c, w)| {
                let t = c.get(k).cloned().unwrap_or_default();
                format!("{}{}", t, " ".repeat(w.saturating_sub(t.chars().count())))
            }).collect();
            println!("| {} |", parts.join(" | "));
        }
    };
    println!("{}", sep);
    line(&headers.iter().map(|h| vec![h.to_string()]).collect::<Vec<_>>());
    println!("{}", sep);
    for r in &cells { line(r); println!("{}", sep); }
}

pub fn parse_rollout(s: Option<&str>) -> Result<Option<i64>> {
    let Some(s) = s else { return Ok(None) };
    let t = s.trim().trim_end_matches('%');
    match t.parse::<i64>() {
        Ok(n) if t.chars().all(|c| c.is_ascii_digit()) && (1..=100).contains(&n) => Ok(Some(n)),
        _ => bail!("--rollout must be a whole number between 1 and 100"),
    }
}

pub fn confirm(prompt: &str) -> bool {
    print!("{}", prompt);
    let _ = std::io::stdout().flush();
    let mut s = String::new();
    let _ = std::io::stdin().read_line(&mut s);
    s.trim().eq_ignore_ascii_case("y")
}

pub fn sha256_file(path: &std::path::Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 { break; }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

/// Python's round(): halves go to the even neighbour.
pub fn py_round(x: f64) -> f64 {
    if (x - x.trunc()).abs() == 0.5 { 2.0 * (x / 2.0).round() } else { x.round() }
}
