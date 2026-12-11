# Fork Build and Update Contract

## 1. Scope / Trigger

Apply this contract when changing fork builds, application update behavior, remote bootstrap, or integrating upstream changes in those areas. The fork shares an upstream base version but has different code; an upstream binary with the same base version is not an interchangeable fork build. The user retired the fork-owned `release.sh` packaging workflow; its archived task remains historical evidence, not current build instructions.

## 2. Signatures

- `./hako cargo build --release --locked` builds the local Linux development-container binary; `./hako release` is retired and must fail with actionable build guidance.
- `HERDR_BUILD_CHANNEL` and `HERDR_BUILD_ID` are compile-time inputs consumed by the existing build metadata code; a plain local build does not automatically provide fork provenance.
- `herdr update` and `herdr channel` are disabled compatibility entry points; they fail with manual build/download guidance.
- `HERDR_REMOTE_BINARY` selects an explicit local fork executable for a Unix remote host, or a complete fork Windows ZIP containing `herdr.exe` and `conpty/` at its root.

## 3. Contracts

- `Cargo.toml` keeps the upstream base version. `src/build_info.rs` defaults to the `stable` channel and base version when build metadata is absent; do not describe a plain build as automatically fork-tagged.
- The intended fork release version is `v<upstream-version>-sparkuru-patch-v<fork-version>(<four-digit-version>)`. Encode the local fork version using one digit for major, two digits for minor, and one digit for patch, left-padding the minor with zero when needed. The supported ranges are major `0–9`, minor `0–99`, and patch `0–9`; equivalently, format `major * 1000 + minor * 10 + patch` as exactly four decimal digits. Examples: `v0.2.0` → `0020`, `v0.17.1` → `0171`, and `v1.2.3` → `1023`.
- The four-digit value identifies the local fork version, not a unique source commit or build. Different upstream versions or builds may share it; retain the complete version and separately recorded source commit for identification.
- The release tag is the entire version string, including the initial `v` and parenthesized four-digit value. For example, use `v0.9.5-sparkuru-patch-v0.2.0(0020)`. Keep existing older tags as historical records; do not rename or delete them to match this convention. Record the full source commit separately; a tag alone does not prove a binary's provenance.
- `herdr --version` must print the application name followed by that same version, for example `herdr v0.9.5-sparkuru-patch-v0.2.0(0020)`. In `herdr status`, the client and server `version` values use the same format; each reports its own binary's version and they can differ.
- Name release archives `herdr-<release-version>-<os>-<arch>.tar.gz`, with `<os>` represented by `linux`, `macos`, or `windows`, and `<arch>` by `x86_64` or `aarch64`. For example: `herdr-v0.9.5-sparkuru-patch-v0.2.0(0020)-linux-x86_64.tar.gz`. This is a naming convention, not proof that every platform/architecture combination is built or published.
- These version and archive conventions specify the desired release behavior; they have not yet been implemented by the current build metadata code or a packaging workflow. In particular, the present `HERDR_BUILD_CHANNEL` / `HERDR_BUILD_ID` formatting does not produce the specified full string automatically. Do not assume a plain local build has a fork release identity, or claim that an artifact exists without verifying it.
- A Windows `.tar.gz` release archive does not by itself satisfy the current remote bootstrap's `HERDR_REMOTE_BINARY` contract, which still requires a complete Windows ZIP containing `herdr.exe` and `conpty/` at its root.
- An ordinary build does not create a distributable archive, checksum, release notes, provenance record or license inventory. Retained Zig/macOS helpers and `scripts/release_licenses.py` remain independent tools; their presence does not establish a maintained packaging workflow.
- When explicitly assembling a Linux musl build with the retained Zig compiler helpers, use Rust's bundled LLD for Rust's final link: Zig 0.16's C driver can inject startup objects despite `-nostartfiles`. For Linux-to-macOS helper builds, include both the SDK framework directory and `usr/lib` in linker search paths, and verify against a real SDK when available.
- If a future fork release workflow is requested, define and validate its build identity, target artifacts, checksums, license and notice materials, overwrite behavior and target smoke-test limits explicitly. Do not present a build or a partial inventory as a verified release package.
- `hako` remains the resource-limited development entry point. Its generic command path must preserve argument secrecy in wrapper logs, UID/GID mapping, process reaping, and the absence of published ports.
- Legacy `update.channel` and `update.version_check` settings remain parseable but cannot re-enable application updates. The `channel` field in legacy status JSON reflects inert configuration, not an active updater. Agent-detection manifest and integration updates remain independent.
- Keep published endpoint codecs and snapshot fields unchanged; suppress application-update notices, upstream release-note menus and announcements at their production and client presentation boundaries. Do not delete existing release-note or announcement files merely to hide stale upstream UI.
- Apply the same presentation filter to cached endpoint snapshots and directly applied active snapshots. Agent surface acknowledgement can promote a cached snapshot back into the active view; preserve agent read watermarks, connection generations and unrelated integration update fields while preventing that promotion from restoring stale upstream prompts.
- Preserve discovery of compatible existing remote servers, safe same-platform local fork binary installation, and explicit `HERDR_REMOTE_BINARY` overrides. Never fall back to an upstream release URL based solely on the shared version.
- Retained installer entry points must not download upstream Herdr; Windows remote bootstrap may use a supplied complete fork ZIP after digest validation. An interrupted ConPTY download cannot leave a partial file in the final cache path or overwrite an existing cache entry.

## 4. Validation and Error Matrix

| Condition | Required result |
| --- | --- |
| `./hako release` | Fail clearly without invoking the deleted wrapper or claiming to publish an artifact. |
| Specified fork release version, tag, or archive | Use the same upstream version, fork version, and four-digit identifier across the specified surfaces; report the client and server independently. |
| Local fork version outside the `1.2.1` digit ranges, such as `v0.2.10` or `v0.100.0` | Reject release version generation with a clear error; do not truncate, wrap, or reuse a colliding four-digit value. |
| Installer invoked without an explicit supported fork package | Refuse to download upstream Herdr and provide current build or fork-download guidance. |
| Remote host needs a platform-specific fork asset and none is available | Fail with manual install or `HERDR_REMOTE_BINARY` guidance before offering an upstream download. |
| Old config, saved update state, or older endpoint advertises an application update | Do not re-enable the updater or show an application-update prompt; keep unrelated update notifications. |
| An old endpoint is activated, reconnected or acknowledged after its agent state changes | Keep both cached and active update presentation fields suppressed without resetting the agent read watermark or hiding integration updates. |

## 5. Good / Base / Bad Cases

- Good: build the local fork with `./hako cargo build --release --locked` and report the executable as a local build without claiming that an archive or checksum was produced.
- Good: a future fork release for upstream `0.9.5` and fork `0.2.0` uses `v0.9.5-sparkuru-patch-v0.2.0(0020)` consistently in the tag, binary output, status values, and archive name.
- Base: an installed compatible remote server is discovered and attached without requiring a release download.
- Bad: a fork at upstream version `0.9.5` silently fetches upstream `0.9.5` and installs it on a remote machine.

## 6. Tests Required

- Run shell syntax/lint and the retained generic `hako` and installer tests when changing those paths. Validate an actual local build where applicable; do not infer cross-platform release-package coverage from it.
- When implementing the intended version identity or release packaging, verify the specified four-digit examples and exact `--version`, client/server status, tag, and archive-name strings; test differing client/server versions, supported boundaries, and rejection of out-of-range fork versions.
- Cover old config plus reload, update/channel rejection and completion, saved and remote update presentation, and remote source selection while preserving independent manifest/integration behavior.
- Keep the frozen endpoint fixtures and ordinary project checks passing. Cross-target build success does not substitute for a target-machine smoke test.

## 7. Wrong vs Correct

Wrong: claim a plain local build has the retired wrapper's fork identity and release artifacts, or download an upstream asset for a remote machine solely because its base version matches.

Correct: describe the actual local build and its metadata, and require an installed or explicitly supplied fork asset for remote bootstrap.
