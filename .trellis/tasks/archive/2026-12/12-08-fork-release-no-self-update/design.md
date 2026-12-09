# Design

## Change boundary

The behavior gap is the fork having only Linux development tooling and inheriting update paths that can install upstream binaries. Release construction belongs in the fork-owned shell tooling. Application update control belongs at CLI, startup/reload, background scheduling, remote installation source selection, and client presentation boundaries; disabling only a default config flag would leave other paths active.

Expected files include root `release.sh`, `hako`, `scripts/hako-setup.sh` or a narrowly scoped helper, fork release documentation, and affected CLI, application/runtime, client presentation, remote attach and tests. Only change files required by the actual call graph. Preserve frozen snapshot/wire fields and keep compatibility with old config; suppress obsolete behavior through producers and presentation rather than changing endpoint codecs.

## Packaging and targets

Read the package version from `Cargo.toml`, identify the exact fork source commit, and record both in filenames/metadata. Set the release build identity to `<upstream>-fork.<short-sha>` so existing server version comparisons distinguish upstream and fork binaries. Keep dependency compatibility checks based on the upstream base version. Stage in a private temporary directory, package the executable with license and required runtime assets, verify archive and checksums, and publish locally only after validation. An existing upstream tag at a different commit must not block building this fork. Never silently replace an existing release output. Native executable smoke tests run only where target and host match; cross-platform validation must state its limits.

Target the upstream-supported Linux x86_64/aarch64, Windows x86_64 and macOS x86_64/aarch64 matrix through Linux `hako`; native platform builds may remain supported. Default to Linux musl and Windows static CRT; macOS must retain required system frameworks. Reuse the existing verified Windows ConPTY packaging implementation. Make SDK, linker, cross-compilation and host requirements explicit and fail clearly if missing; do not accept a Microsoft SDK license or download a proprietary SDK silently. Do not claim cross-platform support solely from static inspection or a mock.

Produce a target-specific dependency license inventory from the locked Cargo graph or actual compiler artifacts, including the known Zig/native components, with verified license and notice material and explicit handling of unavailable sources. Ensure an interrupted automatic ConPTY package download cannot poison a cache or replace an existing user-supplied package. Linux container entry points must map explicitly provided host paths such as `--notes` safely and correctly.

## Runtime and compatibility

Disable both direct CLI and automatic update behavior even if legacy `update.version_check` or channel config is enabled. Do not load stale update state into a visible notification. Remove obsolete update/channel affordances while preserving applicable unrelated menu entries, manifest checks, integrations and frozen protocol fields. Keep or isolate shared version parsing, Windows installer and package-manager helpers still needed elsewhere.

Remote bootstrap may use a user-provided fork binary or an appropriate local fork binary and retain discovery of installed compatible servers; it must not fall back to fetching upstream assets based on the shared base version. Provide a specific error with manual installation guidance. Ensure Windows retains its complete package requirement.

Retained upstream standalone installers must not silently download upstream binaries in this fork. Preserve the Windows installer's explicit local-package operation required by remote installation.

## Risk and rollback

Classify this as release-risk work: CLI, local state, cached endpoint snapshots and remote presentation span multiple surfaces. Protect the frozen endpoint codecs, agent read watermarks and connection generations, integration and manifest updates, and remote source selection. Characterization includes `acknowledging_legacy_endpoint_agent_does_not_restore_upstream_updates`, endpoint compatibility fixtures and unrelated notification tests; the release-risk roundtable reviewed the updater and packaging boundaries. Revert only the task's changed paths if needed; do not touch user caches or unrelated work.
