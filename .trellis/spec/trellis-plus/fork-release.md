# Fork Release and Update Contract

## 1. Scope / Trigger

Apply this contract when changing fork releases, application update behavior, remote bootstrap, or integrating upstream changes in those areas. The fork shares an upstream base version but has different code; an upstream binary with the same base version is not an interchangeable fork build.

## 2. Signatures

- `./hako release [--target TARGET] [--notes FILE] [--conpty-package FILE]` builds all supported targets in the Linux development container; it may also use native tooling on macOS and Windows hosts.
- `./release.sh [--target TARGET] [--notes FILE] [--conpty-package FILE]` runs on a Linux cross-build host or a matching native host. Supported targets are `linux-x86_64`, `linux-aarch64`, `macos-x86_64`, `macos-aarch64`, and `windows-x86_64`.
- `HERDR_MACOS_SDK` names an existing Apple SDK for a Linux-to-macOS build; `HERDR_WINDOWS_SDK_ROOT` optionally names an existing xwin SDK for a Linux-to-Windows build. `hako` mounts explicit SDKs and input files read-only and translates their paths for the container.
- `herdr update` and `herdr channel` are disabled compatibility entry points; they fail with manual build/download guidance.
- `HERDR_REMOTE_BINARY` selects an explicit local fork executable for a Unix remote host, or a complete fork Windows ZIP containing `herdr.exe` and `conpty/` at its root.

## 3. Contracts

- `Cargo.toml` keeps the upstream base version. Release builds set `HERDR_BUILD_CHANNEL=fork` and `HERDR_BUILD_ID` to the 12-character source commit, producing `<base>-fork.<commit>`. Archive names and metadata retain the target and full source commit.
- If `RUSTC` or `ZIG` is set, release preflight and metadata must use the same executable that Cargo and the native build use. A value containing a path separator must be an absolute path; a bare command name is resolved through `PATH`.
- Releases are local artifacts under `dist/<build-version>/<target>/`: an archive, SHA-256 checksum, `release-metadata.txt`, and release notes. Archives include the project license, a traceable inventory of target-relevant locked dependencies and their license materials, vendored native notices, and Windows ConPTY notices where applicable. The inventory explicitly excludes system SDKs. They do not publish, tag, commit, push, or replace existing output.
- Only after the current target's build, package and output checks succeed, report its files, full source commit, suggested `v<build-version>` tag, release description and manual publication steps. Identify the archive and checksum as upload assets, not source files to commit. The tag and remote are not checked or changed by the script; multi-target releases require matching source commits and versions, target smoke tests, and collision-free metadata/notes handling. Without `--notes`, draft commit subjects against a disclosed earlier local tag (preferring fork tags), or recent history if none is available; visibly require review and verified release notes before publication and disclose the history limit. Search all source-commit parents and exclude tags already pointing to that commit.
- Linux release binaries use musl and must have neither an ELF interpreter nor dynamic library dependencies. Rust's bundled LLD performs final linking; the stable `scripts/release-zig-cc.sh` and `scripts/release-zig-ar.sh` helpers supply the native toolchain. Zig 0.16's C driver injects its own startup objects even when Rust requests `-nostartfiles`, so using it as Rust's final linker duplicates the entry point. Windows uses the static MSVC runtime and the verified pinned ConPTY bundle; macOS and Windows still depend on their required OS libraries.
- For Linux-to-macOS builds, the Zig compiler wrappers must add both the SDK framework directory and `usr/lib` to the linker search paths. The latter resolves framework transitive dependencies such as `libobjc`; test against a real SDK as well as minimal fixtures.
- Legacy `update.channel` and `update.version_check` settings remain parseable but cannot re-enable application updates. The `channel` field in legacy status JSON reflects inert configuration, not an active updater. Agent-detection manifest and integration updates remain independent.
- Keep published endpoint codecs and snapshot fields unchanged; suppress application-update notices, upstream release-note menus and announcements at their production and client presentation boundaries. Do not delete existing release-note or announcement files merely to hide stale upstream UI.
- Apply the same presentation filter to cached endpoint snapshots and directly applied active snapshots. Agent surface acknowledgement can promote a cached snapshot back into the active view; preserve agent read watermarks, connection generations and unrelated integration update fields while preventing that promotion from restoring stale upstream prompts.
- Preserve discovery of compatible existing remote servers, safe same-platform local fork binary installation, and explicit `HERDR_REMOTE_BINARY` overrides. Never fall back to an upstream release URL based solely on the shared version.
- Retained installer entry points must not download upstream Herdr; Windows remote bootstrap may use a supplied complete fork ZIP after digest validation. An interrupted ConPTY download cannot leave a partial file in the final cache path or overwrite an existing cache entry.

## 4. Validation and Error Matrix

| Condition | Required result |
| --- | --- |
| Dirty checkout, changed HEAD, or existing output | Refuse release preparation without overwriting files. |
| Missing Rust target, Zig, SDK, platform tool, or Windows package | Fail with actionable prerequisites; do not silently accept a Microsoft license. |
| A dependency lacks required license materials | Identify the package and fail rather than presenting an incomplete inventory as complete. |
| Dynamic Linux interpreter or shared dependency, wrong target architecture, bad Windows bundle or checksum | Reject the artifact. |
| Foreign architecture cannot be executed locally | Inspect/package it and record that the target smoke test did not run. |
| A target build, package verification, or output copy fails | Do not print a successful release summary or suggest that its files are ready to upload. |
| Remote host needs a platform-specific fork asset and none is available | Fail with manual install or `HERDR_REMOTE_BINARY` guidance before offering an upstream download. |
| Old config, saved update state, or older endpoint advertises an application update | Do not re-enable the updater or show an application-update prompt; keep unrelated update notifications. |
| An old endpoint is activated, reconnected or acknowledged after its agent state changes | Keep both cached and active update presentation fields suppressed without resetting the agent read watermark or hiding integration updates. |

## 5. Good / Base / Bad Cases

- Good: a clean fork commit based on upstream `0.9.5` produces `0.9.5-fork.<commit>` assets and checksums, and an extracted native binary reports that exact identity.
- Base: an installed compatible remote server is discovered and attached without requiring a release download.
- Bad: a fork at upstream version `0.9.5` silently fetches upstream `0.9.5` and installs it on a remote machine.

## 6. Tests Required

- Run the fork release fixture on Linux, shell syntax/lint checks, and actual target builds and extracted-binary smoke tests when platform toolchains are available. Report platforms that were only inspected or mocked.
- Cover old config plus reload, update/channel rejection and completion, saved and remote update presentation, and remote source selection while preserving independent manifest/integration behavior.
- Keep the frozen endpoint fixtures and ordinary project checks passing. Cross-target build success does not substitute for a target-machine smoke test.

## 7. Wrong vs Correct

Wrong: equate the upstream `Cargo.toml` version with the fork build identity and download the upstream asset for a remote machine, or use `zig cc` as Rust's final musl linker and produce duplicate startup symbols.

Correct: retain the upstream base version, record the fork commit in the built identity, require an installed or explicitly supplied fork asset for remote bootstrap, and let Rust LLD link the musl executable.
