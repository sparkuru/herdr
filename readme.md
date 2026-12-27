# Herdr

Herdr keeps your terminals and coding agents in one workspace, locally or over SSH.

This fork adds a docked sidebar for files, search and live Git diffs. Codex questions stay visible even while the agent keeps working.

## guide

Download a build from [this fork's releases](https://github.com/sparkuru/herdr/releases) or [build it from source](#build). The upstream installer gives you a different build.

With `herdr` on your PATH, run this from your project directory.

```sh
herdr
```

For a remote project, use your SSH host instead. Here, `dev` is an SSH alias.

```sh
herdr --remote dev
```

To reuse the layout, save it from another local terminal while the remote session is running.

```sh
herdr --remote dev workgroup save web
```

Next time, run `herdr workgroup open web` to reconnect. To recreate the layout in a fresh tab, run `herdr --remote dev workgroup restore web --new-tab`.

Automatic and manual self-updates are disabled. To upgrade, replace the binary with a newer build of this fork.

## features

The examples use the same SSH host `dev` and workgroup `web` as above.

```markdown
Herdr
├── Sessions
│   ├── `herdr`                                               Open the default session
│   ├── `herdr --session <name>`                              Start or attach to a named session
│   ├── `herdr tab list`                                      List tabs
│   └── `herdr pane list`                                     List terminal panes
├── SSH
│   ├── `herdr --remote dev`                                  Connect to a remote workspace
│   ├── `herdr --remote dev status`                           Check the host without starting Herdr
│   └── `herdr --remote dev ports 8080:3000`                  Forward local port 8080 to remote port 3000
└── Workgroups
    ├── `herdr --remote dev workgroup save web`               Save the connection and layout locally
    ├── `herdr workgroup show web`                            Inspect a saved workgroup
    ├── `herdr workgroup open web`                            Reconnect to the saved session
    └── `herdr --remote dev workgroup restore web --new-tab`  Recreate the layout in a new tab
```

This fork also supports offline deployment and data migration.

Port forwarding needs a Unix client. Keep the command running while you use the tunnel.

### workspace

- Browse files, search and check Git status next to your terminal panes, locally or over SSH
- Preview text, code, PNG and JPEG files. Code previews include syntax highlighting
- Follow live Git diffs as an agent edits files
- `Ctrl` + click a file link in agent or shell output to open it
- Transfer files over SSH

Spaces get colors automatically. See [discussion #5426](https://github.com/herdrdev/herdr/discussions/5426) and [alstrup/herdr PR #1](https://github.com/alstrup/herdr/pull/1).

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

## build

Linux x86_64 + Git + Docker. The first `./hako setup` downloads the tools.

```sh
git clone https://github.com/sparkuru/herdr.git herdr
cd herdr
./hako setup
./hako just build
./target/release/herdr --version
./target/release/herdr
```

## more

- [macOS and Windows builds](./docs/fork-release.md#native-builds)
- [Offline bundles and remote deployment](./docs/fork-release.md#offline-full-package)
- [Build and distribution notes](./docs/fork-release.md#build-identity-and-distribution)

Herdr is a personal fork of [herdrdev/herdr](https://github.com/herdrdev/herdr) v0.9.5. See the [original README](./herdr-README.md).

## license

[Apache License 2.0](./LICENSE)
