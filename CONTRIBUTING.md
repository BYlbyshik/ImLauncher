# Contributing to ImLauncher

Use a recent stable Rust toolchain. Windows is the primary build target; install the MSVC C++ build tools and Windows SDK before building.

## Before opening a pull request

1. Keep changes focused on a concrete issue.
2. Add regression coverage when behavior changes.
3. Run the lightweight settings tests when touching instance defaults:

   ```powershell
   cargo test --locked --manifest-path tests/client_options/Cargo.toml
   ```

4. Build the launcher:

   ```powershell
   cargo build --release --locked
   ```

The full application test suite is available through `cargo test --locked --bin imlauncher`. Native UI bindings make it more resource-intensive than the focused harness.

Use `IMLAUNCHER_DATA_DIR` with a separate development directory when testing destructive instance operations. Do not commit worlds, accounts, credentials, runtime downloads, personal configuration, generated fixtures, or logs.

## Bug reports

Include launcher and game versions, loader version, the steps that trigger the problem, and the expected result. Redact logs before attaching them. Small synthetic reproduction packs are preferable to personal game directories.

## Documentation and commit messages

Keep public-facing documentation and commit messages in English. Describe the resulting behavior and how it was verified.
