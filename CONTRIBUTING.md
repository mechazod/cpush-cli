# Contributing to cpush

Thank you for your interest in contributing to `cpush`!

## Development Setup

1. Install [Rust](https://rustup.rs/) (stable toolchain).
2. Clone the repository and build:

```bash
git clone https://github.com/mechazod/cpush-cli.git
cd cpush-cli
cargo build --release
```

## Running Tests

Run the full test suite (including conformance tests against fixtures in `tests/fixtures`):

```bash
cargo test --release --locked
```

## Submitting a Pull Request

1. Fork the repository and create a branch from `main`.
2. Keep changes focused and well-tested.
3. Ensure `cargo test --release --locked` passes with no warnings.
4. Open a pull request with a clear description of what changed and why.

## Code of Conduct

All contributors are expected to follow our [Code of Conduct](CODE_OF_CONDUCT.md).
