# Trellis Plus Project Policy

- ownership: project-shared
- source: project-authored
- tracking: commit this file and its referenced project-owned detail files

Read this index and `.trellis/mainline.md` when starting or resuming a task and before commit or archive. The original project rules and fork-specific upstream policy in `AGENTS.md` remain authoritative. Register this index and each applicable detail in both task context manifests; the loader does not automatically expand these Markdown links. The `AGENTS.md` discovery entry instructs the main session to do so; it does not itself prove worker injection.

**Device safety.** Local builds and tests can crash the workstation. Follow [Remote development](development.md#remote-development) for all agents and tools. If blocked, pause and ask the user to enable or authorize remote execution.

## Rules and loading

| When | Read |
| --- | --- |
| Setting up Trellis on another checkout or revalidating an update | [Initialization and recovery](initialization.md) |
| Every development or review task | [Development principles](development-principles.md) and [Development and validation](development.md) |
| Rust, Herdr runtime, TUI or `ghostty-vt` changes, including pending-question projection | [Architecture and examples](architecture.md) |
| SSH authentication, identity files, remote status and connection reuse | [Direct SSH identity and discovery](remote-ssh.md) |
| Pane Kitty graphics capability and PTY query replies | [Pane graphics](pane-graphics.md) |
| Desktop controls, Workspace, menus and mouse input | [Native UI/UX](native-uiux.md) |
| Fork builds, application updates or remote bootstrap | [Fork build and update contract](fork-release.md) |
| Preparing a commit or task archive | [Commit and archive policy](commit-policy.md) |
| Synchronizing upstream | The FORK DIY section in `AGENTS.md` |

For context registration, run `python3 ./.trellis/scripts/task.py add-context <task> implement <path> <reason>` and repeat for `check`, for each applicable file. Run `python3 ./.trellis/scripts/task.py validate <task>` and `python3 ./.trellis/scripts/task.py list-context <task>`. These commands validate references, not whether an agent actually read them.

## Continuity

Use `.trellis/mainline.md` as a concise pointer to current requirements and evidence, not a second task system. At a relevant status or continuation request, inspect mainline, normal task records, Git state and check results read-only. Default to guided continuation: recommend the next evidenced task and wait for the user's choice. A paused initiative remains paused; serial continuation requires explicit bounded authorization and stops on unclear scope, a failed check, a dirty conflict or an unmet dependency. The main session owns task lifecycle decisions and workers only perform their assigned scope.

Developer journals under `.trellis/workspace/` are project records, not personal platform configuration. After recording a session, keep the developer's index and the developer row in `.trellis/workspace/index.md` consistent; exclude `.trellis/.developer` and runtime pointers from Git. Check commit authorization before allowing the journal command to auto-commit.

## Third-party material

The Trellis runtime and templates are third-party material with their own licensing; see `third_party/index.md`. Preserve their existing notices and keep project policy outside Trellis-managed files. After `trellis update`, recheck this index, the mainline, task context, installed template provenance and notice inventory; do not restore project additions into managed files.
