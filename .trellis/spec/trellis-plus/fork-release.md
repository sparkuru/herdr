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
- New fork releases use `v<upstream-version>-sparkuru-patch-v<fork-version>-<four-digit-version>`. Encode the local fork version using one digit for major, two digits for minor, and one digit for patch, left-padding the minor with zero when needed. The supported ranges are major `0–9`, minor `0–99`, and patch `0–9`; equivalently, format `major * 1000 + minor * 10 + patch` as exactly four decimal digits. Examples: `v0.2.0` → `0020`, `v0.17.1` → `0171`, and `v1.2.3` → `1023`.
- The four-digit value identifies the local fork version, not a unique source commit or build. Different upstream versions or builds may share it; retain the complete version and separately recorded source commit for identification.
- Use the complete version string unchanged for the Git tag, archive names and checksum entries. Preserve existing tags and release assets, including historical tags with parentheses such as `v0.9.5-sparkuru-patch-v0.4.0(0040)`.
- `herdr --version` must print the application name followed by that same version, for example `herdr v0.9.5-sparkuru-patch-v0.4.1-0041`. In `herdr status`, the client and server `version` values use the same format; each reports its own binary's version and they can differ.
- Name release archives `herdr-<release-version>-<os>-<arch>.tar.gz`, with `<os>` represented by `linux`, `macos`, or `windows`, and `<arch>` by `x86_64` or `aarch64`. For example: `herdr-v0.9.5-sparkuru-patch-v0.4.1-0041-linux-x86_64.tar.gz`. This is a naming convention, not proof that every platform/architecture combination is built or published.
- Set `HERDR_FORK_VERSION` to the numeric fork version (for example `0.4.1`) in the stable build environment to derive the fork identity from Cargo’s base version and the canonical numeric triplet. Invalid or out-of-range components fail the build. Ordinary builds retain the base version and preview formatting stays independent. Packaging remains a separate step.
- Package the native Workspace with the Herdr executable. Omit the retired Python Files and Search example from all new archives. Preserve the third-party plugin framework.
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
- Good: a future fork release for upstream `0.9.5` and fork `0.4.1` uses `v0.9.5-sparkuru-patch-v0.4.1-0041` consistently in the tag, binary output, status values, and archive name.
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

## Offline Full archive

1. Scope. Stage 03 consumes five already built fork packages offline. It does not install, publish or fetch them.
2. Commands. Use `python3 scripts/release_full.py assemble VERSION OUTPUT TARGET=ARCHIVE ...` and `python3 scripts/release_full.py verify OUTPUT`. See [the build guide](../../../docs/fork-release.md) for the target names.
3. Format. `herdr-<version>-full.tar.gz` contains schema 1 `manifest.json`, unchanged archives under `packages/`, and license copies under `licenses/<target>/<original-path>`. Compare the complete version, target, platform, architecture, byte sizes and SHA-256 values before reuse.
4. Errors. Reject missing or extra Full files, wrong CPU headers, incomplete ConPTY, inconsistent digests and truncated gzip streams. Never overwrite an existing output.
5. Examples. Both Linux and macOS use x86_64 and aarch64 tarballs. Windows x86_64 requires the complete ZIP with both OpenConsole architectures.
6. Tests. Run `python3 -m unittest scripts.test_release_full` for fixture checks including CLI round trips and isolated extraction.
7. Trust. Manifest consistency alone cannot establish provenance. Verify trusted source checksums separately before assembly or deployment.

## Lifecycle checks

- Resolve the installation root on each host under its login account. An absolute `HERDR_HOME` takes priority. A new release installation defaults to `~/.herdr`. Preserve marker-backed legacy layouts. Read-only probes must leave migration decisions and installation inventories untouched.
- A migration decision belongs to its source and destination. Copy without overwriting, keep source files intact and ask again after incomplete work. Only newly copied plugin files with a matching recorded digest qualify for purge.
- On Unix, stage an upload privately under the selected root, check the received digest before execution, and publish without replacing an existing path. Keep program ownership in `state/installations/<version>.json`, separate from migration history. Reuse compatible running endpoints and require distinct authorization for acquisition, upload and interruption.
- Verify Full inputs with `scripts/release_full.py`. For managed package acquisition, require the complete fork identity, match the target, validate the archive and never infer an upstream fallback from the base version. Full includes a complete Windows ZIP. Metadata access and asset downloads each require consent.
- Stop and uninstall use installed programs only. Bind confirmations to the inspected files. Recheck the plan after stopping sessions. Preserve unknown files and refuse ambiguous ownership. Use disposable lab devices for destructive validation. Record the client digest, server version and unverified targets.
