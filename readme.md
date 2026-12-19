# herdr

diy impl and fixes for herdr.

fork from [herdrdev/herdr](https://github.com/herdrdev/herdr.git) v0.9.5.

original readme check [herdr-README](./herdr-README.md).

## features

- fix
  - [x] spaces color auto enum, refer to [discussion](https://github.com/herdrdev/herdr/discussions/5426) and [pr](https://github.com/alstrup/herdr/pull/1).
  - [x] codex pending question indicator
  - [x] disable herdr self-updates
- function
  - [x] docked sidebar (vscodium view)
    - [x] native workspace files, git status and search (local/ssh)
    - [x] text and local png/jpeg preview
    - [x] code highlighting
    - [x] live git diff preview
    - [ ] remote image preview
    - [x] ctrl-click file links in agents and shells
    - [ ] live markdown preview
    - [ ] trellis/heap status plugin
    - [ ] workspace tips
  - [x] ssh file transfers and port forwarding
  - [x] ssh workgroup save/open/restore (tab layout)
  - [x] offline bundles, remote deployment and data migration
  - [ ] full spaces/agents session recovery
  - [ ] workgroup.herdr: multi-space profiles

## usage

```bash
# build
git clone https://github.com/sparkuru/herdr.git herdr
cd herdr
./hako just build

# dist file
target/release/herdr --version
```

## license

the same as [herdrdev/herdr](https://github.com/herdrdev/herdr.git), Apache License 2.0
