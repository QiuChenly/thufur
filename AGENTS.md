# AGENTS.md

Thufur is a virtual machine app for macOS and Linux with its own VMM. [ARCHITECTURE.md](ARCHITECTURE.md) maps the source tree, [CONTRIBUTING.md](CONTRIBUTING.md) covers building, commits and licensing, and [tests/README.md](tests/README.md) lists the suites.

## Commands

- `make` lists the targets.
- `make check` builds the Metal backend and runs the workspace and device suites, or `make check-metal` instead for Metal changes and `make check-vulkan` on Linux for Vulkan ones. `make check-vmm`, `make check-manager` and `make check-app` cover the VMM, the library and the app, and `make check-targets` builds the portable crates for Linux and Windows.
- Before finishing, run `make format`, `make check-format` and `cargo clippy --workspace --all-targets --offline --locked -- -D warnings`.

## Rules

- Shared code names roles and capabilities, never a platform. Platform code stays in platform modules.
- Validate guest input strictly and report capabilities truthfully. Never hide a rejected command to get a picture on screen.
- Saved formats stay readable from the first App Store release on: `config.toml` and `hardware.json` default missing keys and pass over unknown ones, a changed device section needs a migration, and the fixtures in `tests/formats` must keep reading.
- Versions change only at release: the app's, crates', a driver's `DriverVer`, Thufur Tools', protocols' and the saved state's. Say when a change needs a new one.
- A new crate takes its area's license, and an Apache-2.0 library never depends on a GPL crate. `script/check-licenses` checks both.
- Prefer Rust, and safe code where it works.
- Comments explain why, not what. Don't narrate the code or the change history.
- UI text goes in the localization resources, in English, Simplified Chinese, Traditional Chinese and Japanese.

## Tests

- Extend an existing test before adding one, and add one only for behavior that could regress unnoticed.
- Guest compatibility needs a check on a real guest. A passing build shows nothing about it.
- Keep test resources small, and run large-memory cases with `CHECK_ARGS=--large-memory`.
