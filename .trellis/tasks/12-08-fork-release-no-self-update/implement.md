# Implementation and verification plan

1. Trace release build and packaging prerequisites, self-update producers, CLI, presentation and remote install paths. Record compatibility constraints and supported matrix.
2. Implement fork-owned release and hako tooling with Linux-hosted cross-compilation for all five targets, safe staging, provenance, no overwrite, static linkage defaults, platform prerequisites and required Windows bundle. Document actual usage and limitations without modifying the human-owned root READMEs.
3. Disable app self-update and related UX while preserving manifest/integration updates, endpoint formats, old configuration and safe remote attach behavior. Prevent upstream release fallback for this fork.
4. Add meaningful regression coverage for self-update entry points, stale presentation, separate update features, remote source selection and release packaging/safety. Keep full endpoint fixture contracts.
5. Run shell syntax, ShellCheck and formatting checks, focused Rust and maintenance checks, available platform builds/smoke tests, and broader `just` checks when prerequisites allow. Distinguish executed builds from platform-unavailable cases.
6. Independently review changed behavior and files, inspect `git diff --check` and the complete diff, and record exact results and gaps in the task. Do not commit, tag, or publish without the project's required commit-message alignment and user authorization.
7. Close the identified follow-up gaps: dependency license inventory, interrupted Windows package acquisition, safe host-path mapping, and retained upstream installer entry points. Verify Windows/macOS cross-builds using legally obtained SDKs when available.
