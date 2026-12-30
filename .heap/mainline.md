# Trellis Mainline

## Initiative

- title: prepare the Herdr fork's Trellis workflow and upstream synchronization policy
- objective: make fork-specific decisions discoverable and maintainable without overwriting upstream runtime or user work
- owner decision: the user requested Trellis Plus initialization and a durable FORK DIY upstream policy on 2026-12-07
- parent task: none; initialization evidence is in `.heap/tasks/archive/2026-12/00-bootstrap-guidelines/`

## Completed user-requested task

- `.heap/tasks/archive/2026-12/12-08-fork-release-no-self-update/`: upstream-versioned fork releases and disabled application self-update; task artifacts record implementation and verification.
- `.heap/tasks/archive/2026-12/12-09-agent-sidebar-ask-indicator/`: Codex pending-question indication and retirement of the deleted fork release wrapper, completed in `a702bc17`; task artifacts record implementation and verification.
- `.heap/tasks/archive/2026-12/12-09-docked-plugin-host/`: the first stage of the docked plugin workspace, implemented and verified in `31da2d81`.
- `.heap/tasks/archive/2026-12/12-09-file-git-plugin/`: stage 2 file tree, Git status, search and desktop activity bar completed in `4aec7691`.
- `.heap/tasks/archive/2026-12/12-09-central-file-preview/`: stage 3 local text and image preview completed in `d05b8183`.

## Requirements and sources

- `AGENTS.md`, FORK DIY: the fork layout, upstream integration and project policy discovery rules.
- `readme.md`: fork origin and possible future ideas. Its unchecked feature ideas are proposals, not approved implementation scope or an ordered backlog.
- `AGENTS.md`, universal project rules: released runtime, rendering, platform, API compatibility, testing, documentation and commit constraints.
- Current acceptance: project-owned shared guidelines and task context are discoverable; upstream sync decisions preserve fork-owned work and excluded upstream paths; applicable setup and validation limitations are explicit.
- Non-goals: product feature implementation, pushing, release actions, overwriting local Trellis runtime or reintroducing excluded upstream files.
- UI/UX Pro Max initialization: explicitly declined for this bootstrap; continue normal terminal UI validation.

## Agent 生命周期路线图

[从显式热切换到同机跨 Session 接管](tasks/archive/2026-12/12-27-agent-lifecycle-roadmap/roadmap.md) 已完成 M1 至 M6，代码提交 `0a1ec886`。仅显式放入后台的 Agent 在删除原工作区后继续运行。详见[验收记录和测试边界](tasks/archive/2026-12/12-27-agent-lifecycle-acceptance/verification.md)。

## Continuation

- mode: guided
- serial authorization: none
- active task: none for the server test lab.
- next pulse: none. The bounded Workspace and Remote Workflow implementation finished on 2026-12-15. User desktop review remains optional. Keep the existing services running.

## Ordered work

| order | task | state | readiness and evidence |
| --- | --- | --- | --- |
| 1 | `.heap/tasks/archive/2026-12/00-bootstrap-guidelines/` | completed | Linux build and checks passed; the user accepted recording Windows cross-checking as unverified for this archive. |
| 2 | `.heap/tasks/archive/2026-12/12-08-fork-release-no-self-update/` | completed | Five Linux-hosted release targets and `just check` passed; Windows installer runtime limitations are recorded in the task. |
| 3 | `.heap/tasks/archive/2026-12/12-09-docked-plugin-host/` | completed | Implementation and Linux acceptance checks passed; work committed as `31da2d81`. |
| 4 | `.heap/tasks/archive/2026-12/12-09-file-git-plugin/` | completed | Linux checks and live desktop verification passed. The separate CoW benchmark limitation is recorded in the task. |
| 5 | `.heap/tasks/archive/2026-12/12-09-central-file-preview/` | completed | Linux tests and live Kitty checks passed. The native CoW benchmark limitation remains documented. |
| 6 | `.heap/tasks/archive/2026-12/12-09-docked-plugin-workspace/` | completed | All three stages archived. Parent acceptance recorded in `5a7fdc6c` and confirmed by the user. |
| 7 | `.heap/tasks/archive/2026-12/12-15-workspace-native/` | completed | Four children. Kitty protocol and Konsole direct tests on lab-aio. The existing CoW benchmark limitation remains. |
| 8 | `.heap/tasks/archive/2026-12/12-15-remote-workflow/` | completed | Ten children. Native remote actions, transfers, workgroups, ports and plugin declarations. SSH-only deferred. |
| 9 | `.heap/tasks/archive/2026-12/12-15-server-test-lab/` | completed | Linux matrix, Windows KVM and Apple Silicon hardware. See de85bbeb for Windows transfer and cold connection limitations. |
| 10 | `.heap/tasks/archive/2026-12/12-15-native-uiux/` | completed | Native controls and SSH transfer UX in d81f48db. Linux checks and desktop follow-up limits recorded in verification.md. |
| 11 | `.heap/tasks/archive/2026-12/12-15-remote-minimal-footprint/` | completed | Static SSHX migration and remote installation assessment. Implementation tracked separately. |
| 12 | `.heap/tasks/archive/2026-12/12-16-lab-macos-vms/` | completed | ARM64 restore and SSH verified in bf4b26c8. |
| 13 | `.heap/tasks/archive/2026-12/12-15-herdr-lifecycle/` | completed | Eight stages. Linux amd64 lifecycle and two SSH users verified. Platform and ownership limits in verification.md. |
| 14 | `.heap/tasks/archive/2026-12/12-19-cross-platform-acceptance/` | completed | Five-platform 0043 bundle, migration recovery in 2e37b1ab, lab checks in cd154d99 and 0044 device updates. See verification.md for runtime and test limits. |

## Evidence and decisions

- Existing application and toolchain are described by `Cargo.toml`, `rust-toolchain.toml`, `flake.nix` and `justfile`; source references and validation limits are in `.heap/spec/trellis-plus/`.
- `hako` provides the verified Linux container development entry. The archived task records the checks and the user's acceptance of the missing Windows SDK check; `git log -- .trellis/tasks/archive/2026-12/00-bootstrap-guidelines/` identifies the archive commit once committed.
- Fork exclusions remove the upstream-tracked paths listed in `AGENTS.md` while preserving ignored local Trellis skills and unrelated worktree data.
- On 2026-12-08 the user accepted automatic Space and Agent sidebar colors. Its implementation and verification evidence are archived in `.heap/tasks/archive/2026-12/12-08-space-auto-colors/`.
- The archived fork-release task records the former packaging workflow and its cross-build validation. On 2026-12-10 the user retired its `release.sh` entry point; current build guidance and update/remote safety contracts live in `.heap/spec/trellis-plus/fork-release.md`. Application self-update remains disabled.

## 2026-12-26 Workspace delivery

- `82ab9eed` implements [0050](tasks/archive/2026-12/12-21-workspace-transfer-continuity/prd.md) and the [Workspace workbench](tasks/archive/2026-12/12-26-workspace-workbench/report.md). The user approved local commits and archiving. See the [18 recovery combinations](tasks/archive/2026-12/12-21-0050-continuity-acceptance/verification.md) and [integration record](tasks/archive/2026-12/12-26-workspace-workbench/verification.md) for build details, opt-in Linux supervision, old endpoints and the image CoW benchmark limitation.
- [Files watching](tasks/archive/2026-12/12-21-workspace-files-watch/prd.md) was delivered with 0050. Desktop copy followed in the December 27 update.

## 2026-12-27 Workspace and SSH repository acceptance

- `7ea9a0b1` adds local file copy, Unix permission-aware editing, remote image links and GIFs, Windows paste recovery and SSH diagnostics. All five tasks are archived with the [acceptance report](tasks/archive/2026-12/12-21-remote-terminal-image-preview/report.md). The report links individual verification records, known limitations and distribution follow-ups.
- Final remote `just check` passed. Windows status passed 9/9 and the CoW check passed separately on Btrfs. See [focused acceptance](../scripts/server-lab/README.md#选择最短的有效验收路径). No release or installation change was part of this acceptance.

## 2026-12-27 Workspace organization

- `dcd686ae` adds collapsible sections, hidden entries, background management and moving live terminals, Tabs and Spaces. See [acceptance](tasks/archive/2026-12/12-27-workspace-organization/verification.md) for the 13 desktop scenarios, six-terminal CLI run, transaction recovery, remote checks, performance and preview boundaries.

- `8bee4e28` refines desktop sidebar hierarchy and drag targets. [Sidebar acceptance](tasks/archive/2026-12/12-27-sidebar-polish/verification.md) records 19 native scenarios and render scaling.

- `c1c8ab96` restores plain sidebar headings, anchors hidden entries above + and enables the empty background panel. See [widget acceptance](tasks/archive/2026-12/12-27-sidebar-widgets/verification.md).

- `25a2e6de` keeps both sidebar lists open, frames hidden entries and shows the background drawer on demand. See [drawer acceptance](tasks/archive/2026-12/12-27-sidebar-drawer/verification.md).

- `eb90f1b0` unifies sidebar frames, restores text sorting and places + after visible workspaces. See [transition acceptance](tasks/archive/2026-12/12-27-sidebar-continuity/verification.md).

- `8c763b66` streams supervised Linux terminal output and is the 0070 release candidate. [Preparation and performance evidence](tasks/archive/2026-12/12-27-prepare-0070/verification.md).

## 2026-12-28 Desktop theme

- [Theme modes and contrast verification](tasks/archive/2026-12/12-28-unified-theme/verification.md) covers client-only changes, SSH rollback, Linux performance and the separate preview. Installed 0070 services remain unchanged.
- [Desktop recovery and theme picker](tasks/archive/2026-12/12-28-desktop-recovery/verification.md) records Linux helper recovery, empty workspace actions, independent transparency, preview rollback and the verified local development service.
- [Settings and terminal theme verification](tasks/archive/2026-12/12-28-settings-desktop/verification.md) covers default pane colors, sidebar contrast, all five Settings sections, SSH checks and client performance.
- [Theme gallery verification](tasks/archive/2026-12/12-28-theme-gallery/verification.md) covers card navigation, SSH preview and cancellation, focus queries, Linux checks and the preview build.
- [Theme control and contrast checks](tasks/archive/2026-12/12-28-theme-polish/verification.md) cover current choices, transparent previews and scroll position.
- [Unified Settings verification](tasks/archive/2026-12/12-28-settings-unify/verification.md) covers five sections, row focus, close targets and responsive previews.
- [Rounded Settings groups](tasks/archive/2026-12/12-28-settings-groups/verification.md) covers gallery clipping, border hit targets, five pages and SSH checks at two sizes.
- [Terminal patch color verification](tasks/archive/2026-12/12-28-opaque-patch/verification.md) documents the solid-background regression, SSH captures and retained versus full-frame color parity.

- [0071 release verification](tasks/archive/2026-12/12-28-prepare-0071/verification.md) covers commit `e4146ac8`, compatibility with 0070, performance and all 14 published assets.
- [Live handoff preflight](tasks/archive/2026-12/12-28-handoff-preflight/verification.md) covers safe rejection before disconnect, old servers and SSH restart protection in `f114b2eb`. Legacy handoff methods reject mixed ownership.
- [Mixed PTY live handoff](tasks/archive/2026-12/12-28-mixed-pty-handoff/verification.md) covers negotiated Linux x86_64 transfers, rollback and delayed ownership confirmation in `503a94e8`.
- [Agent pane identity](tasks/archive/2026-12/12-29-agent-pane-identity/verification.md) covers Linux Codex foreground resume reports, shared daemon hook routing, Claude fork and OpenCode selection tests. Verified on the remote Linux builder and committed as `18849637`.
