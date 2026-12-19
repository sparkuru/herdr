# Building this fork

Build from this repository or download an available package from the [fork's releases](https://github.com/sparkuru/herdr/releases). The upstream installer and upstream package-manager packages install a different Herdr build. This fork does not install application updates automatically; build or obtain a newer fork binary and replace it manually.

## Linux development container

On Linux x86_64, install Docker and prepare the project's pinned tools, then build the binary:

```sh
./hako setup
./hako cargo build --release --locked
./target/release/herdr --version
```

The resulting executable is `target/release/herdr` unless Cargo's output directory is configured differently. The first setup or build may need network access for toolchain or vendored dependencies. The binary is built for the container's Linux environment; verify its system-library requirements before using it on another machine.

## Native builds

On macOS, install the pinned Rust toolchain, Zig 0.16.0 and the Xcode command-line tools with a suitable macOS SDK, then run `cargo build --release --locked` from the checkout. On Windows x86_64, use the pinned Rust MSVC target, Visual Studio MSVC build tools and Windows SDK, Zig 0.16.0, Python and `just`; run `just build` from a Visual Studio Developer Command Prompt. The Windows build installs the pinned ConPTY files alongside `herdr.exe`; it may download that package if it is absent and verifies its digest.

Keep `herdr.exe` with its `conpty/` directory when moving a Windows build. Cross-target toolchains and target-machine smoke tests are separate requirements; a successful build on one platform does not verify another platform.

## Build identity and distribution

An ordinary Cargo build uses the package version and defaults to the `stable` build channel unless build metadata is explicitly supplied. Its version alone does not establish that it came from this fork. Record the source commit and any local changes when provenance matters, and verify the actual binary before distributing it.

For a stable fork build, pass the numeric fork version to Cargo inside the build environment. For example, `./hako env HERDR_FORK_VERSION=0.4.1 cargo build --release --locked` with base version 0.9.5 produces `herdr v0.9.5-sparkuru-patch-v0.4.1-0041`. The three decimal components must be in the ranges 0–9, 0–99 and 0–9, with no leading zeros. Check the packaged executable with `--version` and record the source commit separately.

Use the complete version unchanged in the Git tag, archive names and checksum entries. For example, the Linux x86_64 archive would be `herdr-v0.9.5-sparkuru-patch-v0.4.1-0041-linux-x86_64.tar.gz`. Previously published tags with parentheses remain valid. New packages use the built-in Workspace and omit the retired Python Files and Search example.

The former fork release wrapper is retired. The build commands above produce a local executable; they do not by themselves create the former multi-target archives, checksums, release notes or license inventories. When downloading an existing fork release, verify its published checksum before extraction. Retain applicable licenses and notices when preparing a distribution by other means.

For remote connections, use an installed compatible fork binary or the explicit `HERDR_REMOTE_BINARY` override. On Windows the override must be a complete fork ZIP with `herdr.exe` and `conpty/` at its root; a standalone executable is not sufficient. Do not substitute an upstream binary merely because its base version matches.

## Offline full package

The five ordinary, versioned packages can be assembled without network access:

```sh
python3 scripts/release_full.py assemble "$VERSION" "herdr-$VERSION-full.tar.gz" \
  linux-x86_64=herdr-$VERSION-linux-x86_64.tar.gz \
  linux-aarch64=herdr-$VERSION-linux-aarch64.tar.gz \
  macos-x86_64=herdr-$VERSION-macos-x86_64.tar.gz \
  macos-aarch64=herdr-$VERSION-macos-aarch64.tar.gz \
  windows-x86_64=herdr-$VERSION-windows-x86_64.zip
```

The assembler verifies names, archive integrity, ELF/Mach-O/PE architectures,
and the complete Windows ConPTY manifest before writing. The full archive keeps
each original package byte-for-byte under `packages/`, plus `manifest.json` and
license copies at their original relative paths. It rejects unsafe paths,
missing files, corruption and inconsistent metadata. Extract ordinary packages
and the full archive into separate fresh child directories beside any existing
native entry; the verification tool does not write paths from the manifest.
Verify an already assembled package with
`python3 scripts/release_full.py verify herdr-$VERSION-full.tar.gz`.
