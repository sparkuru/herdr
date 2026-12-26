# Herdr

Personal fork of [herdrdev/herdr](https://github.com/herdrdev/herdr) v0.9.5, see the [original README](./herdr-README.md).

## my changes

- Updates
    - [x] Disable both automatic and manual self-updates. To upgrade, replace the binary with a newer build of this fork.
- Fixes
    - [x] Auto-assign colors to spaces, see [discussion #5426](https://github.com/herdrdev/herdr/discussions/5426) and [alstrup/herdr PR #1](https://github.com/alstrup/herdr/pull/1)
    - [x] Show pending Codex questions even while Codex keeps working
- Workspace
    - [x] Dock the sidebar next to the terminal panes, like VSCodium
    - [x] Browse files, check Git status and search locally or over SSH
    - [x] Preview text, PNG and JPEG files locally or over SSH
    - [x] Syntax highlighting in code previews
    - [x] Live Git diffs
    - [x] `Ctrl` + click on file links in agent and shell output
    - [ ] Live Markdown previews
    - [ ] Trellis/Heap status plugin
    - [ ] Workspace tips
- SSH & deployment
    - [x] File transfers and port forwarding over SSH
    - [x] Offline bundles, remote deployment and data migration
- Workgroups & sessions
    - [x] Save and reopen SSH workgroups with their tab layouts
    - [ ] Full session recovery for spaces and agents
    - [ ] Multi-space profiles in `workgroup.herdr`

## build & run

Linux x86_64 + Git + Docker. The first `./hako setup` downloads the tools.

```bash
git clone https://github.com/sparkuru/herdr.git herdr
cd herdr
./hako setup
./hako just build
./target/release/herdr --version
./target/release/herdr
```

See the [fork build guide](./docs/fork-release.md) for macOS and Windows instructions, or download a prebuilt package from [Releases](https://github.com/sparkuru/herdr/releases).

## License

This fork uses the same [Apache License 2.0](./LICENSE) as upstream Herdr.
