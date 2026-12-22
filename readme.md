# Herdr

Personal fork of [herdrdev/herdr](https://github.com/herdrdev/herdr), based on v0.9.5.
It adds a docked Workspace sidebar, SSH tools, and fixes for working with coding agents.

See the [original README](./herdr-README.md) for an overview of Herdr.

## Changes & Roadmap

Checked items are implemented. Unchecked items are ideas for future work.

### Bug Fixes

- [x] Assign colors to spaces automatically. See [discussion #5426](https://github.com/herdrdev/herdr/discussions/5426) and [alstrup/herdr PR #1](https://github.com/alstrup/herdr/pull/1).
- [x] Show when Codex has a pending question, even while it continues working.

### Behavior Changes

- [x] Disable automatic and manual self-updates. To upgrade, replace the binary with a newer build of this fork.

### Enhancements

#### Workspace

- [x] Dock the Workspace sidebar alongside terminal panes, as in VSCodium.
- [x] Browse files, check Git status, and search locally or over SSH.
- [x] Preview text, PNG, and JPEG files locally or over SSH.
- [x] Highlight syntax in code previews.
- [x] Preview live Git diffs.
- [x] Ctrl-click file links in agent and shell output.

#### SSH & Deployment

- [x] Transfer files and forward ports over SSH.
- [x] Save and reopen SSH workgroups with their tab layouts.
- [x] Support offline bundles, remote deployment, and data migration.

### Roadmap

- [ ] Live Markdown previews
- [ ] Trellis/Heap status plugin
- [ ] Workspace tips
- [ ] Full session recovery for spaces and agents
- [ ] Multi-space profiles in `workgroup.herdr`

## Build & Run

On Linux x86_64 with Git and Docker installed, run the following commands.
The first setup downloads the required tools.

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
