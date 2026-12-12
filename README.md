# cpush

A fast, single-binary Rust CLI for managing **CodePush-compatible Over-The-Air (OTA) update servers** (`~4.5 MB`, zero runtime dependencies).

`cpush` lets you authenticate against any compatible CodePush server, manage apps and deployments, bundle and sign React Native or generic asset releases, monitor device adoption, and test update rollouts from your terminal or CI/CD pipeline.

---

## Features

- **Zero runtime dependencies** — single static-ish binary for Linux, macOS (Apple Silicon & Intel), and Windows.
- **Full CodePush workflow** — apps, deployments, releases, promotions, rollbacks, rollouts, and metadata patching.
- **React Native & Hermes support** — `release-react` bundles JS/assets and optionally compiles to Hermes bytecode.
- **Code signing & verification** — RSA key generation (`keygen`), server-side public key registration (`app signing-key`), and local package verification (`verify`).
- **Observability & testing** — real-time device adoption tracking (`adoption`, `devices`), audit logs (`audit`), and an integrated SDK simulator (`test-client`, `smoke-test`).

---

## Installation

### Prebuilt Binaries (Recommended)

Download the latest binary for your platform from [GitHub Releases](../../releases):

- `cpush-linux-x64` (Linux x86_64)
- `cpush-macos-arm64` (macOS Apple Silicon)
- `cpush-macos-x64` (macOS Intel)
- `cpush-windows-x64.exe` (Windows x86_64)

Verify the checksum (optional) and move the binary into your `PATH`:

```bash
chmod +x cpush-macos-arm64
sudo mv cpush-macos-arm64 /usr/local/bin/cpush
cpush --version
```

### Build from Source

Requires [Rust](https://rustup.rs/) (stable):

```bash
git clone https://github.com/mechazod/cpush-cli.git
cd cpush-cli
cargo build --release
# Binary is at ./target/release/cpush
```

---

## Quick Start

Connect `cpush` to your CodePush server:

```bash
# 1. Log in to your server (interactive prompt or pass --access-key)
cpush login https://codepush.example.com

# 2. Verify your session
cpush whoami

# 3. Create an app and inspect its deployment keys
cpush app add MyApp
cpush deployment ls MyApp --keys

# 4. Push a release to Staging
cpush release-react MyApp ios -t 1.0.0 -d Staging
```

Credentials are stored locally in `~/.cpush/config.json`.

---

## Command Reference

### Authentication & Access Keys

| Command | Description |
| :--- | :--- |
| `login <server> [-k <key>]` | Log in to a CodePush server |
| `logout` | Remove saved credentials |
| `whoami` | Show current logged-in user and server |
| `access-key add <name>` | Create a new access key |
| `access-key ls` | List your access keys |
| `access-key rm <name>` | Revoke and remove an access key |

```bash
cpush login https://codepush.example.com -k cp_live_xxxxxxxxx
cpush whoami
cpush access-key add ci-deploy
cpush access-key ls
cpush access-key rm ci-deploy
```

---

### Apps

| Command | Description |
| :--- | :--- |
| `app add <name>` | Create a new app |
| `app ls` | List all apps |
| `app rm <name> [-y]` | Delete an app |
| `app rename <name> <new_name>` | Rename an app |
| `app signing-key <name> [--public-key <pem>] [--clear]` | Show, set, or clear the app's code-signing public key |

```bash
cpush app add MyMobileApp
cpush app ls
cpush app signing-key MyMobileApp --public-key ./cpush-public.pem
cpush app rename MyMobileApp MyMobileAppV2
cpush app rm MyMobileAppV2 -y
```

---

### Deployments

| Command | Description |
| :--- | :--- |
| `deployment add <app> <name>` | Create a deployment (e.g. `Staging`, `Production`) |
| `deployment ls <app> [-k]` | List deployments (`-k` / `--keys` shows deployment keys) |
| `deployment rm <app> <name> [-y]` | Delete a deployment |
| `deployment clear <app> <name> [-y]` | Clear all releases from a deployment |
| `deployment rename <app> <name> <new_name>` | Rename a deployment |
| `deployment history <app> <name> [--oldest-first] [--active-days <n>]` | Show release history and device metrics |

```bash
cpush deployment add MyApp QA
cpush deployment ls MyApp --keys
cpush deployment history MyApp Production --active-days 30
cpush deployment clear MyApp QA -y
```

---

### Releasing Updates

#### `release`
Release a directory, `.zip` archive, or single file to a deployment.

```bash
cpush release MyApp ./build 1.2.0 -d Staging --description "Fix checkout crash"
cpush release MyApp ./bundle.zip "^1.2.0" -d Production --mandatory --rollout 25%
```

#### `release-react`
Bundle a React Native app and release it in one step.

| Flag | Description |
| :--- | :--- |
| `-t, --target-binary-version` | Target binary version or semver range (e.g. `1.0.0`, `^1.0.0`) |
| `--project-dir <dir>` | React Native project root (default: `.`) |
| `-e, --entry-file <file>` | Entry file (default: `index.js`) |
| `-b, --bundle-name <name>` | Custom output bundle filename |
| `--development` | Bundle with `dev=true` |
| `--hermes` | Compile the JS bundle to Hermes bytecode |
| `--extra-bundler-option <OPT>` | Pass extra flags to Metro |

```bash
cpush release-react MyApp ios -t 1.0.0 -d Staging --hermes
cpush release-react MyApp android -t "^1.0.0" -d Production --mandatory --rollout 50%
```

---

### Managing Releases

| Command | Description |
| :--- | :--- |
| `promote <app> <source> <dest>` | Promote a release from one deployment to another |
| `rollback <app> <deployment> [-r <label>]` | Roll back to the previous (or specified) release |
| `patch <app> <deployment>` | Edit release metadata (`-l`, `-t`, `--description`, `-m`, `--disabled`, `-r`) |
| `halt <app> <deployment> [-l <label>]` | Stop offering a release to devices (reversible) |
| `resume <app> <deployment> [-l <label>]` | Offer a halted release again |
| `release-rm <app> <deployment> [-l <label>] [-y]` | Permanently delete a release and its package |
| `keep <app> <deployment> [-l <label>] [--off]` | Pin a release so it never expires (`--off` to unpin) |
| `expiry [--dry-run] [--run]` | Preview or run automatic expiry of unused releases |

```bash
# Promote latest Staging release to Production at 10% rollout
cpush promote MyApp Staging Production -r 10% --description "Gradual rollout"

# Increase rollout to 100%
cpush patch MyApp Production -l v3 -r 100%

# Halt a bad release or roll back
cpush halt MyApp Production -l v3
cpush rollback MyApp Production
```

---

### Code Signing & Verification

| Command | Description |
| :--- | :--- |
| `keygen [--out <dir>] [--encrypt]` | Generate an RSA code-signing key pair (`cpush-private.pem` / `cpush-public.pem`) |
| `verify <package> [--public-key <pem>]` | Check a package zip for safety, hash integrity, and optional signature |

```bash
cpush keygen --out ./keys --encrypt
cpush verify ./dist/release.zip --public-key ./keys/cpush-public.pem
```

---

### Monitoring, Auditing & Testing

| Command | Description |
| :--- | :--- |
| `adoption <app> <deployment> [-l <label>] [--all]` | Show how many devices migrated to a release vs. remaining |
| `devices [app] [-d <dep>] [-l <label>] [--state <s>] [--csv]` | List devices and their status (`migrated`, `downloaded`, `not_downloaded`) |
| `audit [-n <limit>] [-e <event>] [--app <app>] [--since <dur>] [--json]` | View audit logs (`cli.login`, `release.`, `client.download`, etc.) |
| `test-client [app] [-d <dep>] [--key <k>] [-v <ver>]` | Simulate a mobile SDK: check, download, verify, and report |
| `status [--server <url>] [--expect <SHA\|HEAD>]` | Check server readiness and deployed commit |
| `smoke-test [--server <url>] [--keep] [-v <ver>]` | Push updates to a throwaway app and verify with simulated devices |
| `upgrade [--check] [--force]` | Upgrade `cpush` to the latest GitHub Release |

```bash
cpush adoption MyApp Production --all
cpush devices MyApp -d Production --state not_downloaded --csv
cpush audit -n 50 --since 24h --json
cpush test-client MyApp -d Staging -v 1.0.0
cpush smoke-test
```

---

## Contributing & Community

We welcome contributions of all kinds—bug fixes, new features, documentation improvements, and test cases.

- Read [CONTRIBUTING.md](CONTRIBUTING.md) for local setup, running tests, and submitting pull requests.
- Please follow our [Code of Conduct](CODE_OF_CONDUCT.md) in all interactions.

---

## License

MIT — see [Cargo.toml](Cargo.toml).
