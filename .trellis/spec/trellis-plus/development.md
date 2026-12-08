# Development and Validation

## Toolchain and entry points

The root `Cargo.toml` and `rust-toolchain.toml` specify the Rust workspace and Rust 1.96.1. `crates/ghostty-vt/build.rs` requires Zig 0.16.0. `flake.nix` also defines a `nix develop` shell; its availability on a new machine must be checked rather than assumed.

Use `./hako setup` once to prepare the Rust toolchain and the pinned Zig, just, cargo-nextest, Bun and Node tools in ignored `.devhome/`; standalone downloads are verified against the checksums in `scripts/hako-setup.sh`. Then use `./hako cargo build --locked`, `./hako just test-one <filter>` or `./hako just check`. The wrapper runs an ephemeral `rust:1.96.1-trixie` container as the invoking UID/GID with the checkout mounted at `/app`; `HAKO_IMAGE` may select an equivalent image. Docker's init process reaps orphaned pane children, and a local synthetic UID/GID mapping lets tools such as OpenSSH identify the user. Rustup, Cargo and installed tool caches survive container exit, while the normal Rust build output remains in ignored `target/`. Docker access and first-time network downloads are prerequisites; report failures rather than assuming the setup succeeded.

The full Unix `just check` additionally requires the Windows MSVC cross-toolchain and its SDK license. The wrapper does not silently download or accept that license. If Windows cross-checking is required, install `xwin` in the container and follow the explicit `just setup-windows-cross` process in `AGENTS.md`; its SDK is stored under the container's `.devhome/` and persists between wrapper runs. Do not claim that Linux-only checks cover Windows. Herdr is a terminal program with no evidenced browser preview service; the wrapper publishes no ports, and no `dev.sh` service or `preview.sh` is required.

## Project checks

- Use `just test-one <filter>` for a focused existing Rust test; `just test` runs the Rust suite and maintenance checks. The recipes are defined in `justfile`. The upstream GitHub workflow tests explicitly skip when this fork's excluded `.github/workflows/` directory is absent; a present but incomplete directory remains an error.
- `just check` is the project-wide pre-commit gate unless the user explicitly accepts narrower validation; on Unix it includes formatting, Clippy, nextest, maintenance checks, Windows cross lint and docs contracts. Report missing Rust, Zig, Bun, SDK, network or platform prerequisites rather than claiming success.
- For documentation-only or policy edits, use relevant link/context checks and `git diff --check`; do not imply application tests ran. If preparing a commit, the project's `just check` rule still applies unless narrower validation is explicitly accepted.
- For TUI changes, verify the affected terminal interaction, state and relevant dimensions using existing tests and an isolated Herdr session when live behavior is needed. This is a native terminal UI; browser Playwright is not a substitute. The user declined project-local UI/UX Pro Max initialization during this bootstrap; normal UI validation remains required.
- When a change widens a multiplicative rendering or layout path, use `just bench-render-scale` and compare fixed geometry at one and at least fifteen populated panes as required by `AGENTS.md`. For release-sensitive checks and platform-specific work, follow the additional project rules there.

## Submit-ready review

Before commit, completion or archive, compare the actual diff, task acceptance and check results. Classify human review as required when a material check cannot run, a genuine subjective UI or product decision remains, or the affected path needs unavailable hardware, private services or other human-only evidence. Ask for the specific scenario and expected feedback, including checks already run and their results. When residual risk is low, human review may be optional; when a mechanical or documentation change is adequately checked, state why it is not needed. Reuse existing authorization and do not replace automatable validation with a generic smoke-test request.
