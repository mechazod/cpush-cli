use anyhow::Result;
use clap::{Args, Parser, Subcommand};
use cpush::{adoption, admin, release, status, update, util::VERSION};

#[derive(Parser)]
#[command(name = "cpush", version = VERSION, about = "Manage a cpush (CodePush-compatible) server")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Args)]
struct RelOpts {
    #[arg(short = 'd', long = "deployment-name", default_value = "Staging")]
    deployment_name: String,
    #[arg(long, visible_alias = "des")]
    description: Option<String>,
    #[arg(short = 'm', long)]
    mandatory: bool,
    #[arg(long)]
    disabled: bool,
    /// Percentage of users (1-100), e.g. 25 or 25%
    #[arg(short = 'r', long)]
    rollout: Option<String>,
    /// PEM private key to sign the package (or env CPUSH_PRIVATE_KEY_PATH / CPUSH_PRIVATE_KEY)
    #[arg(long)]
    private_key: Option<String>,
}
impl RelOpts {
    fn into(self) -> release::ReleaseOpts {
        release::ReleaseOpts { deployment_name: self.deployment_name, description: self.description, mandatory: self.mandatory, disabled: self.disabled, rollout: self.rollout, private_key: self.private_key }
    }
}

#[derive(Args)]
struct AdoptionSel {
    app: String,
    #[arg(short = 'd', long = "deployment-name", default_value = "Staging")]
    deployment_name: String,
    /// Release label (default: latest)
    #[arg(short = 'l', long)]
    label: Option<String>,
    /// Count devices that checked in within this many days (default 30)
    #[arg(long, default_value_t = 30)]
    active_days: i64,
}
impl AdoptionSel {
    fn sel(&self) -> adoption::Sel {
        adoption::Sel { app: self.app.clone(), deployment_name: self.deployment_name.clone(), label: self.label.clone(), active_days: self.active_days }
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// Log in to a server
    Login { server: String, #[arg(short = 'k', long)] access_key: Option<String> },
    /// Remove saved credentials
    Logout,
    /// Show current login
    Whoami,
    /// Manage access keys
    #[command(subcommand)]
    AccessKey(KeyCmd),
    /// Manage apps
    #[command(subcommand)]
    App(AppCmd),
    /// Manage deployments
    #[command(subcommand)]
    Deployment(DepCmd),
    /// Release a directory, .zip or single file
    Release { app: String, package: String,
        /// Exact version or semver range, e.g. 1.2.3, ^1.2.0, *
        target_binary_version: String, #[command(flatten)] o: RelOpts },
    /// Bundle a React Native app and release it
    ReleaseReact {
        app: String,
        /// ios | android
        platform: String,
        #[arg(short = 't', long)] target_binary_version: Option<String>,
        #[arg(long, default_value = ".")] project_dir: String,
        #[arg(short = 'e', long, default_value = "index.js")] entry_file: String,
        #[arg(short = 'b', long)] bundle_name: Option<String>,
        /// Bundle with dev=true
        #[arg(long)] development: bool,
        /// Compile the bundle to Hermes bytecode
        #[arg(long)] hermes: bool,
        #[arg(long, value_name = "OPT")] extra_bundler_option: Vec<String>,
        #[command(flatten)] o: RelOpts,
    },
    /// Upgrade cpush to the latest release
    Upgrade {
        /// Only report; exit code 10 if an update exists
        #[arg(long)] check: bool,
        /// Reinstall even if already up to date
        #[arg(long)] force: bool,
    },
    /// Create an RSA code-signing key pair
    Keygen {
        /// Folder for cpush-private.pem / cpush-public.pem
        #[arg(long, default_value = ".")] out: String,
        /// Protect the private key with a passphrase
        #[arg(long)] encrypt: bool,
    },
    /// Check a package zip (safety, hash, optional signature)
    Verify { package: String,
        /// PEM public key to verify the signature against
        #[arg(long)] public_key: Option<String> },
    /// Promote a release to another deployment
    Promote {
        app: String, source: String, dest: String,
        /// Release label to promote (default: latest)
        #[arg(short = 'l', long)] label: Option<String>,
        #[arg(short = 't', long)] target_binary_version: Option<String>,
        #[arg(long, visible_alias = "des")] description: Option<String>,
        #[arg(short = 'm', long)] mandatory: bool,
        #[arg(long)] disabled: bool,
        #[arg(short = 'r', long)] rollout: Option<String>,
    },
    /// Roll a deployment back to a previous release
    Rollback { app: String, deployment_name: String,
        /// Label to roll back to (default: previous release)
        #[arg(short = 'r', long)] target_release: Option<String> },
    /// Edit release metadata (rollout, mandatory, disabled...)
    Patch {
        app: String, deployment_name: String,
        /// Release label (default: latest)
        #[arg(short = 'l', long)] label: Option<String>,
        #[arg(short = 't', long)] target_binary_version: Option<String>,
        #[arg(long, visible_alias = "des")] description: Option<String>,
        #[arg(short = 'm', long, value_name = "true|false")] mandatory: Option<bool>,
        #[arg(long, value_name = "true|false")] disabled: Option<bool>,
        #[arg(short = 'r', long)] rollout: Option<String>,
    },
    /// How many devices moved to a release, and how many are left
    Adoption { #[command(flatten)] s: AdoptionSel,
        /// Figures for every release (display only)
        #[arg(long)] all: bool },
    /// List every device (id, binary, running release) and its status vs a release
    Devices {
        app: Option<String>,
        #[arg(short = 'd', long = "deployment-name", default_value = "Staging")] deployment_name: String,
        /// Compare against this release (default: latest)
        #[arg(short = 'l', long)] label: Option<String>,
        #[arg(long, default_value_t = 30)] active_days: i64,
        /// Only devices with this status, e.g. migrated, not_downloaded, downloaded
        #[arg(long)] state: Option<String>,
        /// Machine-readable output
        #[arg(long)] csv: bool,
        /// One-time: add devices that reported installs before tracking existed (from the audit log)
        #[arg(long)] backfill: bool,
    },
    /// Stop offering a release to devices (reversible)
    Halt(AdoptionSel),
    /// Offer a halted release again
    Resume(AdoptionSel),
    /// Delete one release (and its stored package)
    ReleaseRm { #[command(flatten)] s: AdoptionSel, #[arg(short = 'y', long)] yes: bool },
    /// Show/run automatic expiry of unused releases
    Expiry {
        /// Preview what a sweep would do
        #[arg(long)] dry_run: bool,
        /// Run a sweep now (the daily cron does this too)
        #[arg(long)] run: bool,
    },
    /// Pin a release so it never expires (--off to unpin)
    Keep { #[command(flatten)] s: AdoptionSel, #[arg(long)] off: bool },
    /// Show who logged in, changed releases, or downloaded builds
    Audit {
        #[arg(short = 'n', long, default_value_t = 30)] limit: i64,
        /// Event or prefix, e.g. cli.login, release., client.download
        #[arg(short = 'e', long)] event: Option<String>,
        #[arg(long)] app: Option<String>,
        /// Access key name
        #[arg(long)] actor: Option<String>,
        /// Client (device) id, as printed by test-client
        #[arg(long)] client: Option<String>,
        /// e.g. 30m, 24h, 7d
        #[arg(long)] since: Option<String>,
        #[arg(long)] json: bool,
    },
    /// Simulate the mobile SDK: check, download, verify, report
    TestClient {
        /// App name (used to look up the deployment key)
        app: Option<String>,
        #[arg(short = 'd', long = "deployment-name", default_value = "Staging")] deployment_name: String,
        /// Deployment key (skips the lookup; no login needed)
        #[arg(long)] key: Option<String>,
        /// Server URL (default: the one you logged in to)
        #[arg(long)] server: Option<String>,
        /// Binary version the fake app reports
        #[arg(short = 'v', long, default_value = "1.0.0")] app_version: String,
        /// Fake device id (default: random)
        #[arg(long)] client_id: Option<String>,
        /// Pretend the app already runs this package hash
        #[arg(long)] current_hash: Option<String>,
        /// ...and this release label
        #[arg(long)] current_label: Option<String>,
        /// Extract the downloaded package into this directory
        #[arg(long)] out: Option<String>,
        /// Don't send status reports
        #[arg(long)] no_report: bool,
        /// Report DeploymentFailed instead of success
        #[arg(long)] simulate_failure: bool,
    },
    /// Is the server ready, and which commit is deployed?
    Status {
        #[arg(long)] server: Option<String>,
        /// Access key for build details (default: your login)
        #[arg(short = 'k', long)] access_key: Option<String>,
        /// Git repository to compare with (default: current directory)
        #[arg(long, default_value = ".")] repo: String,
        /// Exit 1 unless the deployed commit is this sha (or local HEAD)
        #[arg(long, value_name = "SHA|HEAD")] expect: Option<String>,
    },
    /// Push updates to a throwaway app and fetch them with fresh simulated devices
    SmokeTest {
        #[arg(long)] server: Option<String>,
        /// Keep the throwaway app afterwards
        #[arg(long)] keep: bool,
        /// Binary version the simulated devices report
        #[arg(short = 'v', long, default_value = "1.0.0")] app_version: String,
    },
}

#[derive(Subcommand)]
enum KeyCmd { Add { name: String }, Ls, Rm { name: String } }

#[derive(Subcommand)]
enum AppCmd {
    Add { name: String },
    Ls,
    Rm { name: String, #[arg(short = 'y', long)] yes: bool },
    /// Show/set/clear the app's code-signing public key
    SigningKey { name: String,
        /// PEM public key file to register
        #[arg(long)] public_key: Option<String>,
        /// Stop enforcing signatures
        #[arg(long)] clear: bool },
    Rename { name: String, new_name: String },
}

#[derive(Subcommand)]
enum DepCmd {
    Add { app: String, name: String },
    /// List deployments (latest release + metrics)
    Ls { app: String, /// Show deployment keys
        #[arg(short = 'k', long)] keys: bool },
    Rm { app: String, name: String, #[arg(short = 'y', long)] yes: bool },
    Clear { app: String, name: String, #[arg(short = 'y', long)] yes: bool },
    Rename { app: String, name: String, new_name: String },
    /// Show all releases of a deployment
    History { app: String, name: String, #[arg(long)] oldest_first: bool,
        /// Device activity window in days (default 30)
        #[arg(long, default_value_t = 30)] active_days: i64 },
}

fn run(cli: Cli) -> Result<()> {
    match cli.cmd {
        Cmd::Login { server, access_key } => admin::login(&server, access_key),
        Cmd::Logout => admin::logout(),
        Cmd::Whoami => admin::whoami(),
        Cmd::AccessKey(KeyCmd::Add { name }) => admin::key_add(&name),
        Cmd::AccessKey(KeyCmd::Ls) => admin::key_ls(),
        Cmd::AccessKey(KeyCmd::Rm { name }) => admin::key_rm(&name),
        Cmd::App(AppCmd::Add { name }) => admin::app_add(&name),
        Cmd::App(AppCmd::Ls) => admin::app_ls(),
        Cmd::App(AppCmd::Rm { name, yes }) => admin::app_rm(&name, yes),
        Cmd::App(AppCmd::SigningKey { name, public_key, clear }) => admin::app_signing_key(&name, public_key, clear),
        Cmd::App(AppCmd::Rename { name, new_name }) => admin::app_rename(&name, &new_name),
        Cmd::Deployment(DepCmd::Add { app, name }) => admin::dep_add(&app, &name),
        Cmd::Deployment(DepCmd::Ls { app, keys }) => admin::dep_ls(&app, keys),
        Cmd::Deployment(DepCmd::Rm { app, name, yes }) => admin::dep_rm(&app, &name, yes),
        Cmd::Deployment(DepCmd::Clear { app, name, yes }) => admin::dep_clear(&app, &name, yes),
        Cmd::Deployment(DepCmd::Rename { app, name, new_name }) => admin::dep_rename(&app, &name, &new_name),
        Cmd::Deployment(DepCmd::History { app, name, oldest_first, active_days }) => admin::dep_history(&app, &name, oldest_first, active_days),
        Cmd::Release { app, package, target_binary_version, o } => release::release(&app, &package, &target_binary_version, &o.into()),
        Cmd::ReleaseReact { app, platform, target_binary_version, project_dir, entry_file, bundle_name, development, hermes, extra_bundler_option, o } =>
            release::release_react(&app, &release::ReactOpts { platform, target_binary_version, project_dir, entry_file, bundle_name, development, hermes, extra_bundler_option }, &o.into()),
        Cmd::Upgrade { check, force } => {
            let code = update::run_upgrade(check, force)?;
            if code != 0 { std::process::exit(code); }
            Ok(())
        }
        Cmd::Keygen { out, encrypt } => release::keygen(&out, encrypt),
        Cmd::Verify { package, public_key } => release::verify(&package, public_key),
        Cmd::Promote { app, source, dest, label, target_binary_version, description, mandatory, disabled, rollout } =>
            release::promote(&app, &source, &dest, &release::PromoteOpts { label, target_binary_version, description, mandatory, disabled, rollout }),
        Cmd::Rollback { app, deployment_name, target_release } => release::rollback(&app, &deployment_name, target_release),
        Cmd::Patch { app, deployment_name, label, target_binary_version, description, mandatory, disabled, rollout } =>
            release::patch(&app, &deployment_name, &release::PatchOpts { label, target_binary_version, description, rollout, mandatory, disabled }),
        Cmd::Adoption { s, all } => adoption::adoption(&s.sel(), all),
        Cmd::Devices { app, deployment_name, label, active_days, state, csv, backfill } =>
            adoption::devices(&adoption::DevOpts { app, deployment_name, label, active_days, state, csv, backfill }),
        Cmd::Halt(s) => adoption::halt(&s.sel()),
        Cmd::Resume(s) => adoption::resume(&s.sel()),
        Cmd::ReleaseRm { s, yes } => adoption::release_rm(&s.sel(), yes),
        Cmd::Expiry { dry_run, run } => adoption::expiry(run, dry_run),
        Cmd::Keep { s, off } => adoption::keep(&s.sel(), off),
        Cmd::Audit { limit, event, app, actor, client, since, json } => adoption::audit(&adoption::AuditOpts { limit, event, app, actor, client, since, json }),
        Cmd::TestClient { app, deployment_name, key, server, app_version, client_id, current_hash, current_label, out, no_report, simulate_failure } =>
            status::test_client(app, deployment_name, key, server, app_version, client_id, current_hash, current_label, out, no_report, simulate_failure),
        Cmd::Status { server, access_key, repo, expect } => status::status(server, access_key, &repo, expect),
        Cmd::SmokeTest { server, keep, app_version } => status::smoke_test(server, keep, app_version),
    }
}

fn main() {
    let cli = Cli::parse();
    if !matches!(cli.cmd, Cmd::Upgrade { .. }) {
        update::maybe_notify();
    }
    if let Err(e) = run(cli) {
        eprintln!("Error: {}", e);
        std::process::exit(1);
    }
}
