//! Packaging, signing, releasing, promote / rollback / patch.

use crate::core::*;
use crate::util::*;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Map, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

const IGNORED: [&str; 2] = [".DS_Store", "__MACOSX"];

pub struct ReleaseOpts {
    pub deployment_name: String,
    pub description: Option<String>,
    pub mandatory: bool,
    pub disabled: bool,
    pub rollout: Option<String>,
    pub private_key: Option<String>,
}

fn is_ignored(e: &walkdir::DirEntry) -> bool {
    e.file_name().to_str().map(|n| IGNORED.contains(&n)).unwrap_or(false)
}

fn add_file<W: Write + std::io::Seek>(zw: &mut zip::ZipWriter<W>, full: &Path, arc: &str) -> Result<()> {
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).unix_permissions(0o644);
    zw.start_file(arc, opts)?;
    let mut f = std::fs::File::open(full)?;
    std::io::copy(&mut f, zw)?;
    Ok(())
}

/// Zip a directory (contents at archive root), or wrap a single file.
pub fn build_zip(path: &Path, out: &Path) -> Result<()> {
    let mut zw = zip::ZipWriter::new(std::fs::File::create(out)?);
    if path.is_dir() {
        let mut count = 0;
        for e in WalkDir::new(path).sort_by_file_name().into_iter().filter_entry(|e| !is_ignored(e)) {
            let e = e?;
            if e.file_type().is_file() {
                let rel = e.path().strip_prefix(path)?.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
                add_file(&mut zw, e.path(), &rel)?;
                count += 1;
            }
        }
        if count == 0 { bail!("Directory '{}' contains no files.", path.display()); }
    } else {
        add_file(&mut zw, path, &path.file_name().unwrap().to_string_lossy())?;
    }
    zw.finish()?;
    Ok(())
}

/// Zip only the CodePush/ folder, keeping 'CodePush/' as the archive prefix.
fn zip_codepush_dir(out: &Path, zip_path: &Path) -> Result<()> {
    let mut zw = zip::ZipWriter::new(std::fs::File::create(zip_path)?);
    for e in WalkDir::new(out.join("CodePush")).sort_by_file_name().into_iter().filter_entry(|e| !is_ignored(e)) {
        let e = e?;
        if e.file_type().is_file() {
            let rel = e.path().strip_prefix(out)?.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
            add_file(&mut zw, e.path(), &rel)?;
        }
    }
    zw.finish()?;
    Ok(())
}

// ---------------------------------------------------------------- signing commands
pub fn keygen(out: &str, encrypt: bool) -> Result<()> {
    let out = std::fs::canonicalize(out).or_else(|_| { std::fs::create_dir_all(out)?; std::fs::canonicalize(out) })?;
    let priv_path = out.join("cpush-private.pem");
    let pub_path = out.join("cpush-public.pem");
    if priv_path.exists() || pub_path.exists() {
        bail!("{} or {} already exists. Refusing to overwrite a signing key; choose another --out folder.", priv_path.display(), pub_path.display());
    }
    let passphrase = if encrypt {
        let p1 = rpassword::prompt_password("Passphrase for the private key: ")?;
        let p2 = rpassword::prompt_password("Repeat passphrase: ")?;
        if p1.is_empty() || p1 != p2 { bail!("Passphrases are empty or do not match."); }
        Some(p1)
    } else { None };
    let (priv_pem, pub_pem) = generate_keypair(passphrase.as_deref())?;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true); // never overwrite
    #[cfg(unix)]
    { use std::os::unix::fs::OpenOptionsExt; opts.mode(0o600); }
    opts.open(&priv_path)?.write_all(priv_pem.as_bytes())?;
    std::fs::write(&pub_path, &pub_pem)?;
    let fp = fingerprint(&load_public_key(&pub_pem)?)?;
    println!("Created:\n  private key  {}   (SECRET: back it up, never commit it, never upload it)\n  public key   {}", priv_path.display(), pub_path.display());
    println!("Fingerprint: {}\n", fp);
    println!("Next steps:\n  1. Put the PUBLIC key in the app. Android strings.xml:\n       <string moduleConfig=\"true\" name=\"CodePushPublicKey\">PEM body without the BEGIN/END lines</string>\n     iOS Info.plist: key CodePushPublicKey, the same PEM text.\n  2. Ship a NEW store build with it (devices only verify once the key is in their binary).\n  3. Tell the server (so it rejects unsigned/mis-signed uploads):\n       cpush app signing-key <app> --public-key {}\n  4. Release with:  cpush release-react <app> android --private-key {}", pub_path.display(), priv_path.display());
    Ok(())
}

pub fn load_signing_key(private_key: &Option<String>) -> Result<Option<rsa::RsaPrivateKey>> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let path = private_key.clone().or_else(|| env("CPUSH_PRIVATE_KEY_PATH"));
    let pem = if let Some(p) = path {
        let p = if let Some(rest) = p.strip_prefix("~/") { home_dir().join(rest) } else { PathBuf::from(p) };
        std::fs::read_to_string(&p).map_err(|e| anyhow!("Cannot read the private key: {}", e))?
    } else if let Some(t) = env("CPUSH_PRIVATE_KEY") {
        t.replace("\\n", "\n")
    } else {
        return Ok(None);
    };
    let mut pass = env("CPUSH_KEY_PASSPHRASE");
    if is_encrypted_pem(&pem) && pass.is_none() {
        pass = Some(rpassword::prompt_password("Passphrase for the private key: ")?);
    }
    Ok(Some(load_private_key(&pem, pass.as_deref())?))
}

/// Sign the package if a private key is configured. Returns the zip to upload.
fn maybe_sign(zip_path: &Path, opts: &ReleaseOpts, workdir: &Path) -> Result<PathBuf> {
    let Some(key) = load_signing_key(&opts.private_key)? else { return Ok(zip_path.to_path_buf()) };
    let out = workdir.join("signed-package.zip");
    let lim = Limits::from_env();
    let h = sign_zip(zip_path, &out, &key, &lim)?;
    verify_package(&mut open_zip(&out)?, &key.to_public_key(), &lim)?; // re-verify what we are about to upload
    println!("Signed package (hash {}...).", &h[..12]);
    Ok(out)
}

pub fn verify(package: &str, public_key: Option<String>) -> Result<()> {
    let fail = |e: anyhow::Error| anyhow!("FAILED: {}", e);
    let lim = Limits::from_env();
    let mut zf = open_zip(Path::new(package)).map_err(fail)?;
    match public_key {
        None => {
            let h = package_hash(&mut zf, &lim).map_err(fail)?;
            println!("OK: package is structurally safe. hash {} (signature not checked: no --public-key)", h);
        }
        Some(p) => {
            let key = load_public_key(&std::fs::read_to_string(&p).map_err(|e| fail(e.into()))?).map_err(fail)?;
            let h = verify_package(&mut zf, &key, &lim).map_err(fail)?;
            println!("OK: valid signature for key {}\n    package hash {}", fingerprint(&key)?, h);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- upload
fn already_exists(status: u16, text: &str) -> bool {
    let t = text.to_lowercase();
    (status == 400 || status == 409) && (t.contains("already exists") || t.contains("duplicate"))
}

pub fn upload_release(api: &Api, app: &str, dep: &str, zip_path: &Path, version: &str, o: &ReleaseOpts, quiet: bool) -> Result<Value> {
    let size = std::fs::metadata(zip_path)?.len() as i64;
    let sha = sha256_file(zip_path)?;
    let base = format!("/apps/{}/deployments/{}/release", q(app), q(dep));
    let rollout = parse_rollout(o.rollout.as_deref())?;
    if !quiet {
        println!("Uploading {} package to '{}/{}' (target binary version {})...", fmt_size(size), app, dep, version);
    }
    let prep = api.call("POST", &format!("{}/prepare", base), Some(json!({"sha256": sha, "size": size})))?;
    let desc = o.description.clone().unwrap_or_default();
    let res = if prep.s("mode") == "direct" {
        // Large packages go straight to storage via a one-time signed URL, then the server verifies and records.
        let up = &prep["upload"];
        let method = reqwest::Method::from_bytes(up.s("method").as_bytes())?;
        let mut rb = reqwest::blocking::Client::builder().timeout(std::time::Duration::from_secs(900)).build()?
            .request(method, up.s("url")).body(std::fs::File::open(zip_path)?);
        if let Some(h) = up["headers"].as_object() {
            for (k, v) in h { rb = rb.header(k.as_str(), v.as_str().unwrap_or("")); }
        }
        let r = rb.send().map_err(|e| anyhow!("Upload to storage failed: {}", e))?;
        let (st, text) = (r.status().as_u16(), r.text().unwrap_or_default());
        if st >= 400 && !already_exists(st, &text) {
            bail!("Storage upload failed [{}]: {}", st, text.chars().take(200).collect::<String>());
        }
        let mut body = json!({"sha256": sha, "appVersion": version, "description": desc, "isMandatory": o.mandatory, "isDisabled": o.disabled});
        if let Some(r) = rollout { body["rollout"] = json!(r); }
        api.call_t("POST", &format!("{}/finalize", base), Some(body), 300)?
    } else {
        let mut form = reqwest::blocking::multipart::Form::new()
            .text("appVersion", version.to_string())
            .text("description", desc)
            .text("isMandatory", o.mandatory.to_string())
            .text("isDisabled", o.disabled.to_string());
        if let Some(r) = rollout { form = form.text("rollout", r.to_string()); }
        let part = reqwest::blocking::multipart::Part::reader(std::fs::File::open(zip_path)?)
            .file_name("package.zip").mime_str("application/zip")?;
        form = form.part("file", part);
        api.send(api.builder("POST", &base, 900)?.multipart(form))?
    };
    if !quiet {
        println!("Successfully released {} to '{}' (app version {}, package {}...).", res.s("label"), dep, res.s("appVersion"), &res.s("packageHash")[..12.min(res.s("packageHash").len())]);
    }
    Ok(res)
}

pub fn release(app: &str, package: &str, version: &str, o: &ReleaseOpts) -> Result<()> {
    let api = Api::new(None, None)?;
    let src = std::fs::canonicalize(package).map_err(|_| anyhow!("Path '{}' does not exist.", package))?;
    let tmp = tempfile::Builder::new().prefix("cpush-").tempdir()?;
    let zip_path = if src.is_file() && src.to_string_lossy().to_lowercase().ends_with(".zip") {
        src.clone()
    } else {
        let z = tmp.path().join("package.zip");
        build_zip(&src, &z)?;
        z
    };
    let zip_path = maybe_sign(&zip_path, o, tmp.path())?;
    upload_release(&api, app, &o.deployment_name, &zip_path, version, o, false)?;
    Ok(())
}

// ---------------------------------------------------------------- react native
pub fn detect_binary_version(project: &Path, plat: &str) -> Option<String> {
    if plat == "android" {
        let s = std::fs::read_to_string(project.join("android/app/build.gradle")).ok()?;
        let re = regex::Regex::new(r#"versionName\s*=?\s*["']([^"']+)["']"#).unwrap();
        return re.captures(&s).map(|c| c[1].to_string());
    }
    let ios = project.join("ios");
    for dir in std::fs::read_dir(&ios).ok()?.flatten() {
        let plist = dir.path().join("Info.plist");
        if !plist.is_file() || plist.to_string_lossy().contains("/Pods/") { continue; }
        let Ok(v) = plist::Value::from_file(&plist) else { continue };
        let Some(ver) = v.as_dictionary().and_then(|d| d.get("CFBundleShortVersionString")).and_then(|v| v.as_string()).map(String::from) else { continue };
        if ver.starts_with("$(") {
            let re = regex::Regex::new(r#"MARKETING_VERSION = "?([^;"]+)"?;"#).unwrap();
            for x in std::fs::read_dir(&ios).ok()?.flatten() {
                if x.path().extension().map(|e| e == "xcodeproj").unwrap_or(false) {
                    if let Ok(s) = std::fs::read_to_string(x.path().join("project.pbxproj")) {
                        if let Some(c) = re.captures(&s) { return Some(c[1].trim().to_string()); }
                    }
                }
            }
        } else {
            return Some(ver);
        }
    }
    None
}

fn hermes_compile(project: &Path, bundle: &Path) -> Result<()> {
    let sub = match system_name() { "Darwin" => "osx-bin", "Linux" => "linux64-bin", "Windows" => "win64-bin", _ => "" };
    let exe = project.join("node_modules/react-native/sdks/hermesc").join(sub)
        .join(if cfg!(windows) { "hermesc.exe" } else { "hermesc" });
    if !exe.is_file() { bail!("hermesc not found at {} (React Native 0.69+ required for --hermes)", exe.display()); }
    let out = PathBuf::from(format!("{}.hbc", bundle.display()));
    println!("Compiling bundle to Hermes bytecode...");
    let st = Command::new(&exe).arg("-emit-binary").arg("-out").arg(&out).arg(bundle).arg("-O").status()?;
    if !st.success() { bail!("hermesc failed."); }
    std::fs::rename(&out, bundle)?;
    Ok(())
}

fn find_in_path(name: &str) -> bool {
    let exts: Vec<&str> = if cfg!(windows) { vec![".cmd", ".exe", ".bat", ""] } else { vec![""] };
    std::env::var_os("PATH").map(|p| std::env::split_paths(&p).any(|d| exts.iter().any(|e| d.join(format!("{}{}", name, e)).is_file()))).unwrap_or(false)
}

pub struct ReactOpts {
    pub platform: String,
    pub target_binary_version: Option<String>,
    pub project_dir: String,
    pub entry_file: String,
    pub bundle_name: Option<String>,
    pub development: bool,
    pub hermes: bool,
    pub extra_bundler_option: Vec<String>,
}

pub fn release_react(app: &str, r: &ReactOpts, o: &ReleaseOpts) -> Result<()> {
    let api = Api::new(None, None)?;
    let project = std::fs::canonicalize(&r.project_dir)?;
    let plat = r.platform.to_lowercase();
    if plat != "ios" && plat != "android" { bail!("platform must be 'ios' or 'android'"); }
    if !project.join("package.json").is_file() { bail!("No package.json in {} (use --project-dir).", project.display()); }
    if !find_in_path("npx") { bail!("npx not found. Install Node.js."); }
    let version = r.target_binary_version.clone().or_else(|| detect_binary_version(&project, &plat))
        .ok_or_else(|| anyhow!("Could not detect the {} binary version. Pass it with -t/--target-binary-version.", plat))?;
    println!("Target binary version: {}", version);

    let bundle_name = r.bundle_name.clone().unwrap_or_else(|| if plat == "ios" { "main.jsbundle".into() } else { "index.android.bundle".into() });
    let out = tempfile::Builder::new().prefix("cpush-").tempdir()?;
    let cp = out.path().join("CodePush");
    std::fs::create_dir_all(&cp)?;
    let bundle_path = cp.join(&bundle_name);
    let mut args: Vec<String> = vec!["react-native".into(), "bundle".into(), "--platform".into(), plat.clone(), "--entry-file".into(), r.entry_file.clone(),
        "--bundle-output".into(), bundle_path.display().to_string(), "--assets-dest".into(), cp.display().to_string(),
        "--dev".into(), r.development.to_string()];
    if r.hermes { args.extend(["--minify".into(), "false".into()]); }
    for opt in &r.extra_bundler_option { args.extend(opt.split_whitespace().map(String::from)); }
    println!("Running: npx {}", args.join(" "));
    let mut cmd = if cfg!(windows) { let mut c = Command::new("cmd"); c.args(["/C", "npx"]); c } else { Command::new("npx") };
    if !cmd.args(&args).current_dir(&project).status()?.success() { bail!("react-native bundle failed."); }
    if r.hermes { hermes_compile(&project, &bundle_path)?; }
    let zip_path = out.path().join("package.zip");
    zip_codepush_dir(out.path(), &zip_path)?;
    let zip_path = maybe_sign(&zip_path, o, out.path())?;
    upload_release(&api, app, &o.deployment_name, &zip_path, &version, o, false)?;
    Ok(())
}

// ---------------------------------------------------------------- promote / rollback / patch
fn compact(m: Map<String, Value>) -> Value { Value::Object(m.into_iter().filter(|(_, v)| !v.is_null()).collect()) }

pub struct PromoteOpts { pub label: Option<String>, pub target_binary_version: Option<String>, pub description: Option<String>, pub mandatory: bool, pub disabled: bool, pub rollout: Option<String> }

pub fn promote(app: &str, source: &str, dest: &str, o: &PromoteOpts) -> Result<()> {
    let mut b = Map::new();
    b.insert("label".into(), json!(o.label));
    b.insert("appVersion".into(), json!(o.target_binary_version));
    b.insert("description".into(), json!(o.description));
    b.insert("isMandatory".into(), if o.mandatory { json!(true) } else { Value::Null });
    b.insert("isDisabled".into(), if o.disabled { json!(true) } else { Value::Null });
    b.insert("rollout".into(), json!(parse_rollout(o.rollout.as_deref())?));
    let res = Api::new(None, None)?.call("POST", &format!("/apps/{}/deployments/{}/promote/{}", q(app), q(source), q(dest)), Some(compact(b)))?;
    println!("Successfully promoted '{}' of '{}' to '{}' as {}.", res.s("originalLabel"), source, dest, res.s("label"));
    Ok(())
}

pub fn rollback(app: &str, dep: &str, target: Option<String>) -> Result<()> {
    let body = match target { Some(t) => json!({"targetRelease": t}), None => json!({}) };
    let res = Api::new(None, None)?.call("POST", &format!("/apps/{}/deployments/{}/rollback", q(app), q(dep)), Some(body))?;
    println!("Successfully rolled back '{}' to the package from {} (new release {}).", dep, res.s("originalLabel"), res.s("label"));
    Ok(())
}

pub struct PatchOpts { pub label: Option<String>, pub target_binary_version: Option<String>, pub description: Option<String>, pub rollout: Option<String>, pub mandatory: Option<bool>, pub disabled: Option<bool> }

pub fn patch(app: &str, dep: &str, o: &PatchOpts) -> Result<()> {
    let mut b = Map::new();
    b.insert("label".into(), json!(o.label));
    b.insert("appVersion".into(), json!(o.target_binary_version));
    b.insert("description".into(), json!(o.description));
    b.insert("rollout".into(), json!(parse_rollout(o.rollout.as_deref())?));
    b.insert("isMandatory".into(), json!(o.mandatory));
    b.insert("isDisabled".into(), json!(o.disabled));
    let res = Api::new(None, None)?.call("PATCH", &format!("/apps/{}/deployments/{}/release", q(app), q(dep)), Some(compact(b)))?;
    println!("Successfully updated release {} of '{}'.", res.s("label"), dep);
    Ok(())
}
