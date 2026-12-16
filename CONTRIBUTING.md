# Contributing to Thufur

Every commit must agree to the [Contributor License Agreement](#cla) below.

## What to contribute

Thufur takes bug fixes, compatibility fixes for guests and hosts, and corrections to its documentation and translations. It doesn't take new features as contributions for now, so open a feature request that describes what you need. For a fix of more than a few lines, open an issue first to agree on the approach.

## Building and testing

You need an Apple Silicon Mac with Xcode, the Rust toolchain that [`rust-toolchain.toml`](rust-toolchain.toml) pins, Docker for the native dependencies, the firmware and the Windows drivers, and `shfmt` and [cargo-about](https://github.com/EmbarkStudios/cargo-about) from Homebrew. Run `make` to list the targets. Start with `make deps`, which fetches the crates and builds the pinned native dependencies, since every other target builds offline. `make firmware` builds the UEFI and BIOS firmware.

- `make check` builds the Metal backend, then tests the workspace and the device on it. `make check-metal` runs the same checks under Metal's validation, in place of `make check`.
- `make check-vmm`, `make check-manager` and `make check-app` test the VMM, the VM library and the app.
- `make thufur` builds the `thufur` command, which runs machines without the app and needs no developer account. `make app` signs with the maintainer's team and entitlements that Apple grants to each developer.
- `make check-targets` checks that the crates without host code still build for Linux on ARM64 and x86-64 and Windows on x86-64.
- `make package-linux` builds the Linux packages in an Ubuntu 24.04 container, with the third-party notices. `LINUX_ARCH=amd64` builds the x86-64 ones on macOS. On Linux, `make install-linux` builds and installs the app.
- `make driver` cross-builds the Windows drivers, as [`src/driver/README.md`](src/driver/README.md) describes, and the guest test programs in [`tests/README.md`](tests/README.md).
- Before sending a change, run `make format`, `make check-format` and `cargo clippy --workspace --all-targets --offline --locked -- -D warnings`.

Add a test only when a change could regress unnoticed and no existing test covers it, and prefer extending an existing test. A change to how a guest behaves also needs a check on a real guest, since compiling alone does not show compatibility.

## Commits

Use [Conventional Commits](https://www.conventionalcommits.org/): `type(scope): summary`, such as `fix(vmm): …` or `feat(app): …`, with one coherent change per commit. End each commit message with this trailer, which accepts the CLA for that commit and which [`script/check-cla`](script/check-cla) checks:

```text
CLA: I agree to CONTRIBUTING.md#cla
```

## Licensing

Thufur is split by area: the VMM and the network, configuration, command-line and firmware-build components around it are Apache-2.0, and everything else is GPL-3.0-or-later. Each crate states its license in `Cargo.toml` and links to its text, and files that differ from their directory say so at the top. An Apache library must not depend on a GPL crate. [`script/check-licenses`](script/check-licenses), run by `make check-format`, checks the crates.

## CLA

This Contributor License Agreement is adapted from the Apache Software Foundation's Individual Contributor License Agreement, version 2.0. It lets Akarin, Thufur's maintainer, distribute Thufur under its open-source licenses and under other terms, including those of the Mac App Store. You keep the copyright in your contributions.

1. **Definitions.** "You" means the copyright owner, or the legal entity authorized by the copyright owner, that makes this agreement with the Maintainer. "Maintainer" means Akarin and anyone Akarin assigns this agreement to. "Contribution" means any original work of authorship, including any changes or additions to existing work, that You intentionally submit to the Maintainer for inclusion in Thufur, in any form, including commits, patches, pull requests, issues and comments, except what You conspicuously mark as "Not a Contribution".
2. **Copyright license.** You grant the Maintainer, and recipients of software the Maintainer distributes, a perpetual, worldwide, non-exclusive, no-charge, royalty-free, irrevocable copyright license to reproduce, prepare derivative works of, publicly display, publicly perform, sublicense and distribute Your Contributions and such derivative works. The Maintainer may license and distribute them under any terms, including licenses other than those Thufur uses at the time, proprietary terms, and the terms of app stores such as Apple's Mac App Store, and may relicense Thufur as a whole.
3. **Patent license.** You grant the Maintainer, and recipients of software the Maintainer distributes, a perpetual, worldwide, non-exclusive, no-charge, royalty-free, irrevocable (except as stated in this section) patent license to make, have made, use, offer to sell, sell, import and otherwise transfer the work, where the license applies only to those patent claims licensable by You that are necessarily infringed by Your Contributions alone or by their combination with the work to which You submitted them. If any entity institutes patent litigation against You or any other entity, including a cross-claim or counterclaim in a lawsuit, alleging that Your Contribution, or the work to which You contributed, constitutes direct or contributory patent infringement, then any patent licenses granted to that entity under this agreement for that Contribution or work end as of the date such litigation is filed.
4. **Authority.** You represent that You are legally entitled to grant these licenses. If Your employer has rights to intellectual property that You create, You represent that You have permission to make Contributions on its behalf, or that it has waived such rights for Your Contributions.
5. **Originality.** You represent that each of Your Contributions is Your original creation, and that Your submission includes complete details of any third-party license or other restriction, including related patents and trademarks, of which You are personally aware and which are associated with any part of Your Contributions.
6. **No other obligations.** You are not expected to provide support for Your Contributions, except to the extent You wish to. Unless required by applicable law or agreed to in writing, You provide Your Contributions on an "AS IS" basis, without warranties or conditions of any kind, either express or implied, including any warranties or conditions of title, non-infringement, merchantability or fitness for a particular purpose.
7. **Work that is not Yours.** If You wish to submit work that is not Your original creation, submit it separately from any Contribution, identifying its source and any license or other restriction, including related patents, trademarks and license agreements, of which You are personally aware, and conspicuously marking it as "Submitted on behalf of a third party: [named here]".
8. **Changes.** You agree to notify the Maintainer of any facts or circumstances of which You become aware that would make these representations inaccurate in any respect.
9. **Acceptance.** You accept this agreement for a commit by including the trailer `CLA: I agree to CONTRIBUTING.md#cla` in its message, and for any other Contribution by submitting it after accepting it for a commit. The commit's author name and email identify You.

Questions about this agreement go to the maintainer at i@zhs.moe.
