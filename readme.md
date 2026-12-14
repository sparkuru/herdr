# herdr

diy impl and fixes for herdr.

fork from [herdrdev/herdr](https://github.com/herdrdev/herdr.git) v0.9.5.

original readme check [herdr-README](./herdr-README.md).

## features

- fix
  - [x] spaces color auto enum, refer to [discussion](https://github.com/herdrdev/herdr/discussions/5426) and [pr](https://github.com/alstrup/herdr/pull/1).
  - [ ] ...
- function
  - [ ] spaces/agents sessions recover mechanism.
  - [ ] workgroup.herdr: spaces workgroup profile.
  - [ ] append docked sidebar (vscodium view):
    - [x] workspace files tree
    - [x] git status
    - [x] workspace file/context search
    - [ ] live preview, code highlight; quick preview for md/images when clicking a URL in the agent-cli
    - [ ] trellis/heap status plugin
    - [ ] workspace tips
  - [ ] ...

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
