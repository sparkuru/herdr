# Building a fork release

This fork keeps the upstream package version in `Cargo.toml`. Release builds append `-fork.<12-character source commit>` to the executable version and archive name, so two forks based on the same upstream version remain distinguishable. Herdr does not install application updates itself; build a newer checkout or download a release from this fork's repository.

For compatibility, `herdr status client --json` still reports the configured `channel` value. It is a legacy setting and does not select an update source or enable application updates in this fork.

A release requires a clean checkout with a committed `HEAD`. The script reads the package version, records the full source commit and refuses to replace an existing output. It creates local files only; it does not tag, publish, install, or push.

For direct builds, `RUSTC` and `ZIG` may name a command on `PATH` or an absolute executable path. The script checks and records those selected tools; relative paths are rejected because build steps run in different directories.

Git's clean status excludes ignored files, including local build caches. Use an isolated checkout and controlled caches when release inputs must be limited to the recorded commit. The first build may need network access to fetch Zig dependencies pinned by the vendored terminal library; an existing `vendor/libghostty-vt/zig-pkg/` cache can satisfy these downloads.

## Build from Linux

Install Docker, then prepare the existing container toolchain and the desired Rust targets:

```sh
./hako setup
./hako rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl \
  x86_64-pc-windows-msvc x86_64-apple-darwin aarch64-apple-darwin
./hako release --target linux-x86_64
```

For AArch64, use `--target linux-aarch64`. Linux builds use Rust's bundled linker and Zig 0.16.0 to compile musl C components. The release script checks that the resulting ELF has no dynamic interpreter or shared-library dependencies. Building for a different target does not run its binary; smoke-test that archive on the target machine before publishing. Unset `RUSTFLAGS` and `CARGO_ENCODED_RUSTFLAGS` so Cargo cannot override the required target linker configuration.

`./release.sh` can also run directly on Linux with Python 3.11 or later, Rust 1.96.1, the selected Rust target, Zig 0.16.0 and `readelf` installed. `./hako release` uses the existing ephemeral Linux container and its `.devhome/` caches; it does not install Rust targets implicitly.

The notice inventory reads license files shipped with the selected Rust toolchain. If those files are missing from a minimal Rust installation, install its `rust-docs` component before building a release.

### macOS targets

Supply an existing, appropriately licensed Apple macOS SDK directory. The wrapper mounts it read-only inside the container:

```sh
HERDR_MACOS_SDK=/path/to/MacOSX.sdk ./hako release --target macos-aarch64
HERDR_MACOS_SDK=/path/to/MacOSX.sdk ./hako release --target macos-x86_64
```

The script does not download an Apple SDK. Project libraries are statically linked where supported, but the executable requires Apple's system libraries and frameworks. The script inspects the Mach-O architecture and rejects non-system dynamic libraries. It does not run a macOS executable on Linux.

### Windows target

An xwin-provided Microsoft CRT and Windows SDK are required. You can install xwin in the container and use the existing setup command, which asks for Microsoft's license acceptance before downloading the SDK:

```sh
./hako cargo install xwin --locked
./hako just setup-windows-cross
./hako release --target windows-x86_64
```

Alternatively, set `HERDR_WINDOWS_SDK_ROOT=/path/to/xwin-splat` on `./hako release` to mount an existing SDK read-only. The script does not accept Microsoft's license or download the SDK implicitly. It validates the static MSVC runtime and bundles Microsoft's pinned ConPTY binaries and notices. The packaging script downloads the pinned package into `target/conpty/` if absent and verifies its recorded SHA-256; use `--conpty-package /path/to/package.nupkg` to supply an existing package instead. The ZIP contains `herdr.exe`, `conpty/`, the notices, and `LICENSE` at its root. Windows system DLLs and the bundled ConPTY runtime remain dynamic dependencies.

## Native macOS and Windows builds

On macOS, `./hako release --target macos-aarch64` or `macos-x86_64` uses native tooling. Install Rust 1.96.1, the selected Rust target, Zig 0.16.0, Python 3.11 or later, and the Xcode command-line tools with their macOS SDK.

On x86_64 Windows, use Git Bash, Rust 1.96.1 with `x86_64-pc-windows-msvc`, Visual Studio MSVC build tools and Windows SDK, Zig 0.16.0, and Python 3.11 or later. Start Git Bash from a Visual Studio Developer Command Prompt so Cargo can find the MSVC linker and SDK, then run `./hako release --target windows-x86_64`.

## Output and verification

Each target writes a separate directory under `dist/<upstream-version>-fork.<source-commit>/<target>/`. It contains the archive, an adjacent `.sha256` file, `release-metadata.txt`, and `release-notes.md`. Archives include the project's license and a traceable, conservative inventory of locked dependencies and their available license or notice materials. The inventory records its limitations: system SDKs and operating-system components are excluded, the exact Rust self-contained musl source version is not identified, and some objc2 material uses a clearly marked MIT template. Review those details before publication. The script verifies the archive, its checksum, required files and the displayed version when the target matches the host. Inspect the metadata's `packaged_version_smoke_test` field; `not-run-foreign-target` means a target-machine test is still required.

To add verified change notes, pass `--notes path/to/notes.md`. On Linux, `hako` mounts this file and any explicitly supplied ConPTY package read-only, including files outside the checkout. Without notes, the script drafts a source-history list: it searches all parent histories for a local fork tag, then any earlier local tag, and otherwise lists recent commits. Tags already pointing at the source commit are excluded from the baseline. The displayed baseline may be an upstream tag and the list is limited to 100 commits (20 without a tag); it is not a verified changelog. Review it and replace the visible TODO with the relevant changes and compatibility notes before publishing. Verify a downloaded archive using its SHA-256 file, extract it, and run the included executable. When using a Windows ZIP with `HERDR_REMOTE_BINARY`, provide the complete ZIP, not the executable alone.

After a successful build and package verification, the script prints the current target's files, source commit, suggested `v<build-version>` tag, release description and manual publishing steps. Its archive and checksum are the release assets; `dist/` is ignored and is not a source commit. Review the description and complete any TODO before using it. The tag is only a suggestion: verify the intended fork remote and check for existing local and remote tags and releases before creating it at the displayed commit. Push the branch containing that commit and the tag yourself, then create the release and upload the assets.

For a release with multiple targets, build and test each one separately and confirm their metadata records the same `source_commit` and `build_version`. Each target has its own `release-notes.md` and `release-metadata.txt`; combine the descriptions and rename metadata by target if you choose to upload it, so names do not collide. A cross-build alone does not verify execution on the target platform.
