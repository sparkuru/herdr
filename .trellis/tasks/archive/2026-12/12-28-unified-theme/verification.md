# Desktop theme verification

Base revision 7af52c105617cc16fa69a077917a6fa2bb520642. Recording at 00:05–15 shows the loss of label contrast and 00:22–32 shows different Tab and sidebar backgrounds. This is evidence of the visible mismatch only. In the original client, the theme resolver leaves sidebar_bg at Reset while the Tab uses panel_bg. The client marks the host background stale on an appearance change until a background report arrives. A fixed theme need not receive a fresh report to draw its own background.

## Ownership and risks

| catrice job | Scope | Protected behavior |
|---|---|---|
| unified-theme-settings | Client configuration, theme selection and preview | Host changes during preview, config reload, cancellation and persistence |
| unified-theme-rows | Space and Agent foregrounds and backgrounds | Identity across endpoints, stable hue, animation, compact view, automatic colors off |
| unified-theme-chrome | Native controls and Workspace | Tab selection and hover, popup readability, terminal cell isolation |
| unified-theme-fixtures | Existing client expectations | Retain geometry, focus, hover and overflow assertions |
| unified-theme-onboarding | Initial theme persistence | Preserve Auto on first setup and existing explicit choices |

## Linux validation

All five jobs ran with OpenCode's default opencode-go/iceman-contributor-free model and default effort. The primary session reviewed the integrated changes. No endpoint codec, persisted session or pane output changed. The client owns preview state. Colors with unavailable RGB are left unresolved. For working agents, the foreground must cover the brightest animation phase even when the current frame alone would allow the original color.

- Linux x86_64 via hako remote on lab-aio (hack4fun). The initial locked nextest run executed 4,772 tests, with 4,768 passing, four failures and 21 skipped. After the fixes, the focused run exposed three more assumptions about unadjusted foregrounds. Final run 267b0d2f-591f-4964-9cc0-3cc20a657e83 passed all 612 selected client shell, theme and onboarding tests including the earlier failures. No second full run.
- Maintenance, hot-path architecture, integration assets, documentation contracts and config reference checks passed. The fork skips five absent workflow checks. No Windows or macOS build.
- The task context manifests validate. Automatic context injection can truncate architecture.md at 32 KiB. The desktop theme contract appears near the beginning.
- Isolated Linux terminal, 120×40. An old rose-pine-dawn configuration without mode retained Fixed. The final client showed RGB 250/244/237, terminal default in Transparent and 24/24/37 in the dark preview. Escape restored the initial ANSI capture byte for byte. Earlier interaction checks covered keyboard save and reopen, mouse preview, a read-only configuration write failure with rollback, and successful transparent save after restoring permissions.
- Real SSH from apne3-ops-bastion-04, 118×36, using the final client, separate client settings and a named test session on hack4fun. Fixed → Transparent → Escape restored identical ANSI output. Test servers were stopped separately. Host appearance changes and stale reports were covered by client tests. The user's actual terminal theme was not changed.
- Preview built from the task working tree on lab-aio, snapshot herdr-build.SEhCUSqs, stripped debug binary 0.9.5, SHA-256 e167e24a6002581e1a63120e113e79f25757b3fae0eced1af656fe7b856a21d7. Subsequent edits only affected tests. Previous preview backed up under .local/theme-validation/previous-preview-herdr. Both installed versions and default servers remain v0.9.5-sparkuru-patch-v0.7.0-0070. Protocol 22 and endpoint generation 1 are compatible.

## Desktop walkthrough

在本机新开的独立终端运行，避免嵌套 Herdr。各条命令都可以单独复制。先看只读状态，再选择远端或本机。

```sh
/home/wkyuu/cargo/repo/42-herdr/.local/preview/herdr --remote lab-aio status
```

```sh
/home/wkyuu/cargo/repo/42-herdr/.local/preview/herdr --remote lab-aio
```

```sh
/home/wkyuu/cargo/repo/42-herdr/.local/preview/herdr
```

按默认快捷键 Ctrl+b，再按 s。用方向键或鼠标预览模式和主题。观察 Tab、Spaces、Agents 的背景和文字，按 Esc 取消。Enter 会保存到实际配置。

在目标机器的空闲终端先运行 `hostname` 和 `pwd` 确认位置，再手动进入样例。远端 hack4fun 使用下列入口。

```sh
cd /tmp/HERDR_PREVIEW_FILES
```

本机 apne3-ops-bastion-04 使用下列入口。

```sh
cd /home/wkyuu/cargo/repo/42-herdr/.local/preview/files/repo
```

两端已检查 repo 的暂存、未暂存和未跟踪文件以及非 Git 的 plain。打开 WORKSPACE 查看 README.md、Git 变更和 RemoteDemo 搜索结果。从 repo 执行 `cd ../plain` 检查非仓库行为。远程状态显示原生 Files、Git、Search、纯文本和高亮预览可用，图片支持彩色缩略图，Kitty 未确认。本机插件独立于远端原生能力。这些样例供人工体验，本轮没有逐项操作其图形界面。

## Render scaling and review

Final just lint passed, including cargo fmt --check and Clippy with warnings denied. The primary session accepted all five catrice jobs. git diff --check passed.

Client shell composition, fixed 120×40 geometry on lab-aio. Each pair is 1 → 15 populated panes, in microseconds.

| Scenario | Baseline median | Candidate median | Baseline p95 | Candidate p95 |
|---|---:|---:|---:|---:|
| Background workspaces | 404 → 432 | 401 → 426 | 679 → 487 | 460 → 472 |
| Active panes | 450 → 429 | 442 → 443 | 455 → 455 | 477 → 509 |

At 15 panes the median changed by −1.4% and +3.3% respectively. Active p95 rose by 54 µs. These samples describe one machine and do not establish a latency guarantee. On both revisions just bench-render-scale ran seven profiles successfully and rejected the native image profile on ext4 because CoW retention was unavailable. Each matching release test executable then passed that profile on a temporary Btrfs mount in a network-disabled container with source retention enabled at 1 and 15 panes. The mounts were released. Local logs are in .local/theme-validation/{baseline,baseline-cow,final-scale,final-cow}.log.
