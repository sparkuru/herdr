# Development and Validation

## Remote development

**Local builds and tests can destabilize or crash the workstation.** Run builds, tests, Clippy and other compilation checks only on the trusted remote builder. Do not run these jobs in local containers either. Container memory limits are per container, so concurrent jobs can exhaust host memory. Never raise local limits or retry locally after a failure such as SIGKILL.

The coordinating agent must include this restriction in every delegated assignment, including OpenCode and catrice jobs. Workers return changes and suggested checks to the coordinator, who runs the remote commands. Keep the actual SSH alias and expected hostname in local settings and supply both on each invocation.

If the remote builder is unavailable, SSH or prerequisites fail, or approval review rejects the transfer or execution, stop the affected work. Explain the blocker and ask the user to restore access or authorize the remote build, including any required source transfer. Wait for remote access and approval before continuing. Never fall back to local execution.

All build and test recipes below are arguments to the remote entry point. Linux x86_64 is the default target.

```bash
HAKO_REMOTE_HOST=builder HAKO_REMOTE_HOSTNAME=buildbox ./hako remote cargo build --locked
HAKO_REMOTE_HOST=builder HAKO_REMOTE_HOSTNAME=buildbox ./hako remote just test-one remote::
HAKO_REMOTE_HOST=builder HAKO_REMOTE_HOSTNAME=buildbox ./hako remote just hako-test
HAKO_REMOTE_HOST=builder HAKO_REMOTE_HOSTNAME=buildbox ./hako remote cargo fmt --all -- --check
```

The examples use placeholders. `HAKO_REMOTE_HOST` is a required SSH alias. `HAKO_REMOTE_HOSTNAME` optionally checks the result of `hostname` before sync. Use normal SSH host key verification. The local machine needs Bash, Git, sha256sum, SSH and rsync. The builder needs Bash, rsync, flock, Docker and the usual hako prerequisites.

Check the builder's AGENTS.md before remote work. Use a private `/tmp/agent.XXXXXX` snapshot for each invocation. The default reusable cache root is `/opt/agent/herdr`. It must already exist, be owned by the build user, have mode 0700 and contain no symlinks in its path. Never fall back to the builder's home. An explicit `HAKO_REMOTE_ROOT` can select a private subdirectory of that root or a previously approved directory under `/opt/herdr-workspace/` where host policy permits. When restoring a cache after transferring older file timestamps, force Cargo to reconsider the affected crate roots and verify the resulting binary digest.

1. Run `./hako remote <command> [args...]` from the checkout. The wrapper checks batch SSH and architecture, creates a private directory, prints its path and syncs the working files selected in `scripts/hako-remote.sh`. This includes staged, unstaged and non-ignored untracked build inputs. Deleted files stay absent. Check the list when adding a build input outside existing paths. Keep credentials, task records and local tool state out of source transfers.
   For `cargo fmt`, the wrapper limits sync to Rust sources, manifests, lockfile, formatting and toolchain configuration, hako and its setup script. This command does not need the full build tree.
2. On the first run, optional `HAKO_REMOTE_SEED` names one existing Herdr directory under the builder's home. Only its Cargo registry, Rust toolchains and tools are copied. Without a seed the wrapper initializes missing tools with `./hako setup`. Avoid copying an entire `.devhome`. Each snapshot generates its own UID/GID mapping.
3. A per-checkout lock serializes use of the Cargo registry, Rust toolchains, tools and `target`. Retrieve artifacts from the printed persistent target directory before another build can replace them. Export other required output there during the command. The snapshot is disposable even on failure. Check cleanup after an interruption and report any exact residual path. Never sweep unrelated directories by name.
4. The default remote container memory limit is 4 GiB. For a large Linux test build use `HAKO_REMOTE_MEMORY=9g` with the normal host settings on the same invocation. Keep test concurrency at its default. Do not increase local limits.

| Condition | Expected result |
| --- | --- |
| Missing or invalid alias, nested remote or retired release command | Exit 2 before SSH or Docker |
| Unexpected hostname or platform | Stop before uploading files |
| SSH or required tools unavailable | Pause and ask the user to restore remote access or authorize a remote build |
| Remote command fails | Preserve its status and diagnose remotely without a local rerun |

For wrapper changes, run `just hako-test` through the remote entry and verify cache reuse on a second invocation. Check that quoted arguments and empty strings survive and a deliberate nonzero exit is propagated. A fresh agent session should select the configured builder for a routine check without a separate source upload.

## Toolchain and entry points

The root `Cargo.toml` and `rust-toolchain.toml` specify the Rust workspace and Rust 1.96.1. `crates/ghostty-vt/build.rs` requires Zig 0.16.0. `flake.nix` also defines a `nix develop` shell; its availability on a new machine must be checked rather than assumed.

The remote wrapper uses `./hako setup` on the builder to prepare the Rust toolchain and the pinned Zig, just, cargo-nextest, Bun and Node tools in ignored `.devhome/`; standalone downloads are verified against the checksums in `scripts/hako-setup.sh`. The wrapper runs an ephemeral `rust:1.96.1-trixie` container as the invoking UID/GID with the checkout mounted at `/app`; `HAKO_IMAGE` may select an equivalent image. Docker's init process reaps orphaned pane children, and a local synthetic UID/GID mapping lets tools such as OpenSSH identify the user. Rustup, Cargo and installed tool caches survive container exit, while the normal Rust build output remains in ignored `target/`. Docker access and first-time network downloads are prerequisites; report failures rather than assuming the setup succeeded.

For an optimized Linux build, pass `cargo build --release --locked` to the remote entry point. See [the fork build and update contract](fork-release.md) and `docs/fork-release.md`. The fork's former release packaging wrapper is retired, so this command does not by itself create release archives, checksums, or verified fork build metadata.

The editable defaults near the start of `hako` limit each container to 2 CPUs, 4 GiB memory, no additional swap and 256 PIDs. Cargo builds and both nextest and Rust test runners default to one worker; Rayon defaults to two threads. Adjust the defaults there or override `HAKO_CPUS`, `HAKO_MEMORY`, `HAKO_MEMORY_SWAP`, `HAKO_PIDS_LIMIT`, `HAKO_CARGO_JOBS`, `HAKO_TEST_THREADS` and `HAKO_RAYON_THREADS` in the environment. If `HAKO_MEMORY` is overridden without `HAKO_MEMORY_SWAP`, the combined memory-and-swap limit follows the new memory limit. These limits apply per container; concurrent containers can exceed them in aggregate.

The full Unix `just check` additionally requires the Windows MSVC cross-toolchain and its SDK license. The wrapper does not silently download or accept that license. If Windows cross-checking is required, install `xwin` in the container and follow the explicit `just setup-windows-cross` process in `AGENTS.md`; its SDK is stored under the container's `.devhome/` and persists between wrapper runs. Do not claim that Linux-only checks cover Windows. Herdr is a terminal program with no evidenced browser preview service; the wrapper publishes no ports, and no `dev.sh` service or `preview.sh` is required.

## Project checks

- Use `just test-one <filter>` for a focused existing Rust test; `just test` runs the Rust suite and maintenance checks. The recipes are defined in `justfile`. The upstream GitHub workflow tests explicitly skip when this fork's excluded `.github/workflows/` directory is absent; a present but incomplete directory remains an error.
- `just check` is the project-wide pre-commit gate unless a higher-priority fork constraint or explicit user decision limits validation; on Unix it includes formatting, Clippy, nextest, maintenance checks, Windows cross lint and docs contracts. The fork's default Linux-amd64-only build rule takes precedence over the Windows cross-target stage: run the applicable Linux checks and report that stage as unrun unless the user requests a full build, release or explicitly authorizes that cross-check. Report missing Rust, Zig, Bun, SDK, network or platform prerequisites rather than claiming success.
- For documentation-only or policy edits, use relevant link/context checks and `git diff --check`; do not imply application tests ran. If preparing a commit, the project's `just check` rule still applies unless narrower validation is explicitly accepted.
- For TUI changes, verify the affected terminal interaction, state and relevant dimensions using existing tests and an isolated Herdr session when live behavior is needed. This is a native terminal UI; browser Playwright is not a substitute. The user declined project-local UI/UX Pro Max initialization during this bootstrap; normal UI validation remains required.
- When a change widens a multiplicative rendering or layout path, use `just bench-render-scale` and compare fixed geometry at one and at least fifteen populated panes as required by `AGENTS.md`. For release-sensitive checks and platform-specific work, follow the additional project rules there.

## Submit-ready review

Before commit, completion or archive, compare the actual diff, task acceptance and check results. Classify human review as required when a material check cannot run, a genuine subjective UI or product decision remains, or the affected path needs unavailable hardware, private services or other human-only evidence. Ask for the specific scenario and expected feedback, including checks already run and their results. When residual risk is low, human review may be optional; when a mechanical or documentation change is adequately checked, state why it is not needed. Reuse existing authorization and do not replace automatable validation with a generic smoke-test request.

## Installed machines and personal PC

1. Scope. When the user asks to update Herdr across machines, include the local workstation, `lab-aio`, `pve-iidaro`, `mba` and, when available, `windows-iidaro`. Respect narrower requests. An all-machine update includes Windows x86_64 and macOS ARM64 delivery builds. Ordinary development stays Linux amd64.
2. Identity. Use `ssh -o BatchMode=yes -o ConnectTimeout=6 windows-iidaro "hostname && whoami"`. Expect `vxworks-dev` and `vxworks-dev\wkyuu` case-insensitively. The personal PC's install root is `D:\bin\herdr`. Since the 0044 migration, the user PATH points to `D:\bin\herdr\bin`, the executable is `D:\bin\herdr\bin\herdr.exe` and data lives under `%USERPROFILE%\.herdr`. Confirm with `Get-Command herdr` and `herdr migration inspect`. Keep the stable bin path and avoid reintroducing the obsolete standalone release paths.
3. Boundaries. The personal PC is for the user's installed program and data only. Never use it for development, compilation, test runs or disposable fixtures. Build elsewhere. Deliver the verified Windows package including ConPTY. Back up before replacement and respect the user's instructions for interruption, migration and cleanup.
4. Errors. If unreachable, report the skipped PC and continue with independent devices. Stop on an identity mismatch. Preserve originals on migration or verification failure. Never substitute the Windows lab guest for this PC.
5. Examples. A request to update all personal installations includes the reachable PC. An ordinary Windows test uses the separate lab account through the jump host.
6. Deployment checks. Compare the installed version and digest with the candidate. Verify the effective data root, migration status and saved workspaces before deleting authorized backups. Distinguish the running service from the on-disk executable. A directory name alone does not identify the version.
7. SSH distinction. Direct `ssh windows-iidaro` reaches the personal PC. The Windows test machines below are separate devices. Permissions on one machine do not apply to others.

## Isolated Server lab

### 1. Scope and trigger

Use the lab for SSH bootstrap, compatibility, file transfer, recovery and lifecycle acceptance on lab-aio. See [the operating guide](../../../scripts/server-lab/README.md) for image and binary preparation. Keep the developer's default session and personal SSH settings outside the test devices.

### 2. Commands

From the checkout, use `python3 scripts/server-lab/matrix.py "$RUN"` for a fresh private run under `/opt/herdr-workspace/lab`. Use `--report-only` to validate existing evidence. Use `devices.py create|verify|destroy RUN PROFILE` for individual devices and `recovery.py RUN` to exercise interruption cleanup.

### 3. Contracts

Available Windows x86_64 test machines (compare identities case-insensitively before use):

| Connection | Identity check | Expected host and account |
| --- | --- | --- |
| `ssh windev` | `ssh -o BatchMode=yes -o ConnectTimeout=8 windev "hostname && whoami"` | `DESKTOP-T9FOF7M`, `desktop-t9fof7m\wkyuu` |
| `ssh -J windows-iidaro dev@192.168.9.24` | `ssh -o BatchMode=yes -o ConnectTimeout=6 -J windows-iidaro dev@192.168.9.24 "hostname && whoami"` | `DESKTOP-PNR0UK6`, `desktop-pnr0uk6\dev` |

On 2026-12-21 `windev` reported Windows 10 AMD64 build 19045 and OpenSSH for Windows 9.5p1. Its existing `lab-aio` SSH alias reached `hack4fun`. Use a private temporary directory for candidates and preserve the existing Herdr installation. The separate jump-host destination reported an elevated SSH session on 2026-12-19. Administration and UAC approval were authorized for that destination only. Verify privileges before elevated work.

If a device is unreachable or lacks a prerequisite, record the reason and try the other suitable test machine. The Windows KVM guest on lab-aio is the fallback. Use `python3 scripts/server-lab/windows_probe.py "$RUN"` per the operating guide for Windows target checks. Stop on an identity mismatch. Preserve application test failures as failures. Linux builds and tests continue to use lab-aio.

For a disposable Apple Silicon VM, run `macos_guest.sh herdr-mac01` through the guest agent with the tester public key on stdin. Pin the new guest host key through that console before forwarding loopback port 49273. Run `python3 scripts/server-lab/macos_probe.py "$RUN"` from lab-aio against a clone of a powered-off baseline. Keep the guest private key inside its VM and the tester private key on lab-aio.

`device.json` identifies the owner, full Docker ID, generated alias, image, platform, host and guest CPU, artifact and sample hashes. Check the label, mounts, loopback address, pinned key and guest identity before interaction. Each disposable client receives only the generated device identity. The native client checks status before first attach, after attach and on reconnect. Preserve generation-one endpoint compatibility.

`matrix/report.json` schema 1 contains host comparisons and results by profile. Each valid attempt records the client and installed program hashes, running version, endpoint negotiation and file capabilities. Share only allowlisted summaries. Keep raw logs, access material, binaries and disk images under the private run directory.

### 4. Validation and errors

A missing optional device yields `not_run`. Missing or inconsistent evidence yields `unknown`. A failed check or residual resource yields `failed`. Stop scheduling on residual resources. A reported false capability yields `unsupported`, an absent capability stays `unknown`. A changed or unknown host comparison prevents success.

### 5. Cases

A full device must reproduce samples and negotiated state on a fresh second instance. An empty device first reports a missing executable. An old compatible endpoint can retain terminal access without file capabilities. A wrong alias, label, host key, architecture or unexpected mount must prevent use.

### 6. Required assertions

Exercise real SSH and terminal input. Verify the README round trip by digest, permission and quota errors by unchanged inventories, and recovery by an interrupted client plus a surviving sibling. Compare host configuration, installation, state, sample files and process identities. Reject malformed evidence and keep verified attempts when a subsequent attempt fails.

### 7. Interpretation

For macOS ARM64, confirm the pane's Context root before file requests. Compare the boot ID, shell PID and terminal across connections. After restoring from the baseline, verify the test marker is absent and the host key, executable and sample hashes match. A host comparison spanning unrelated installation changes remains inconclusive. Record any narrower repeat with its exact scope.

Using a matching version string alone can conflate distinct fork builds. Compare hashes and record the source revision. Keep QEMU user-mode results separate from native execution. A verified PE or Mach-O archive and a successful KVM storage reset leave guest OS acceptance pending until live system evidence exists.
