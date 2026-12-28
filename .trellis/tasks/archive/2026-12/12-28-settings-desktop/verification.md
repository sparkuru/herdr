# Desktop Settings 验收

基线 7af52c10，加上 12-28-unified-theme 与 12-28-desktop-recovery 已验收的未提交内容。原始快照与日志位于 .local/settings-desktop。未改用户配置或正式安装。六项 OpenCode 工作按 implement.md 分工。

录屏 00:00 浅宿主透明，Files 与 Search 过淡；00:51 透明开关导致列表跳回 Dark；01:19 浅色实底后 Pane 保持深色。实机对照用本地 tmux 118×36、独立配置和独立 SSH 命名会话，实际连接 hack4fun 的 0070，未修改默认服务器。改前 catppuccin-latte 实底的 shell 提示符背景为 SGR 49，空白仍为宿主默认。基准会话已关闭。

## 验证经过

- 早期文档先于配置字段同步，配置参考契约曾失败。字段落盘后远端重跑 174 项维护测试、6 项热路径架构、18 + 9 + 28 项集成资产和 7 项文档检查均通过。跳过 fork 不含的 5 项工作流。开发中间快照的类型、借用、缺失绘制函数、重复测试模块等错误已逐项修复。
- 客户端 herdr-build.kyB85wEI，Linux x86_64 debug 去调试符号，0.9.5，SHA256 2807eebd3a1a675129a7db71cc6e736201da8f5464c5858c5d1a3dd40eaf1e2e。此快照 bin 编译完成，test 构建因重复测试模块中断。单独通过原生 SSH 连 0070 的临时命名会话。实色 catppuccin-latte 默认色实测前景 RGB 76,79,105，背景 239,241,245，提示符索引色保留。宽屏五页截图在 .local/settings-desktop/wide-*。鼠标切换透明后焦点仍为 gruvbox-light，Esc 后与进入前 ANSI 捕获完全一致。跨页选择 symbols、声音 off、herdr 通知和 3 秒显示，确认 Enter 前独立配置文件内容不变，应用后四项写入，重开得到 ◐ × ✓ ○ 预览。没有安装集成或变更实际用户设置。
- 发现 72×18 时部分选项不可见，Integrations 文字重影。只读配置保存失败，草稿保留且文件未变，但缺少可见错误。退回对应作业处理。
- herdr-build.rUv4Pmip 全套 Linux nextest 共 4801 项，4799 通过，2 项失败，另 21 跳过。恢复实色离线端点 overlay0 + DIM 和集成状态 not found 的原语义。修复后 herdr-build.OAKb4lZ1 运行 client::shell、theme 和 toast 范围 667/667 通过，含上述两项、卡片最后一项、窄屏 2/4/8 个控件命中和保存失败提示。cargo fmt --check、cargo clippy --all-targets --locked -- -D warnings 通过。未再次运行全套，未做跨平台构建。
- OAKb4lZ1 预览 SHA256 ba50d91360ab18949ce625bf22cfa736d625d93863c2038ba2ea9e9c325544a7。第二个独立 SSH 会话实测 72×18 五页显示，包括符号、试听按钮、通知时长与集成状态。只读文件下可见 failed to save settings，原文件不变。恢复写权限按 Enter 即保存原草稿。编辑 Indicators 时手工修改独立配置的声音、通知，2 秒内界面未自动刷新，应用后外部改动保留，重开看到 Sound Off 与 Via terminal。临时命名会话已停止。40×12 仍有 Esc close 入口，发现顶部提示文字截断后只改该字符串。未实听声音、执行安装或切换用户真实宿主配色。

## 渲染基准

hack4fun，固定 120×40，1 → 15 个有内容的窗格，客户端合成耗时 µs。相对于 12-28-desktop-recovery 的同一基准。性能数据受单次采样环境影响。

| 场景 | 上版中位数 | 当前中位数 | 上版 p95 | 当前 p95 |
|---|---:|---:|---:|---:|
| 后台工作区 | 393 → 432 | 403 → 436 | 433 → 439 | 465 → 486 |
| 前台分屏 | 448 → 450 | 450 → 450 | 452 → 455 | 462 → 452 |

15 窗格中位数分别 +0.9% 和持平。后台 p95 增加 47 µs，前台减少 3 µs。just bench-render-scale 在 ext4 通过 7/8，原生图片源保留要求 CoW。用原 release 测试程序在临时 Btrfs、断网容器内补测 1/1 通过，保留源开启，挂载已释放。日志见 .local/settings-desktop/{settings-scale,cow}.log。

## 交付

- 最终构建来自 lab-aio / hack4fun 的 herdr-build.OPhvaczx，Linux x86_64 debug 去调试符号，版本 0.9.5，SHA256 8f87c395747c46ca94d9a5180107257385e2ad52840e496c9538498a2b25b4fa。确认仅 40×12 的一行文案不同。fmt 检查、构建和 config check 成功。原预览目标保留，仓库 .local/preview/herdr 指向新文件。用此入口独立 SSH 会话检查 40×12 显示 Settings、Resize to edit settings.、Esc close，按 Esc 正常退出，已停止该测试会话。
- 真实默认服务只查状态。apne3-ops-bastion-04 开发服务 0.9.5 沿用上轮构建，保留 11 个工作区。两端正式版 v0.9.5-sparkuru-patch-v0.7.0-0070 正常。协议 22 / endpoint generation 1，兼容且无需重启。新建客户端即可体验。
- catrice 六个作业均由 OpenCode opencode-go/iceman-contributor-free 默认强度交付，MA 复核通过。未提交或推送。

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

按 Ctrl+b 再按 s。用 Tab 切页，方向键移动，Space 选择或试听。可先改 Indicators 再去 Toasts，Esc 取消，Enter 在普通设置页应用草稿。Integrations 的安装会影响目标端，浏览时无需安装。

在目标机器的空闲终端先运行 `hostname` 和 `pwd` 确认位置，再手动进入样例。远端 hack4fun 使用下列入口。

```sh
cd /tmp/HERDR_PREVIEW_FILES
```

本机 apne3-ops-bastion-04 使用下列入口。

```sh
cd /home/wkyuu/cargo/repo/42-herdr/.local/preview/files/repo
```

两端已检查 repo 的暂存、未暂存和未跟踪文件以及非 Git 的 plain。打开 WORKSPACE 查看 README.md、Git 变更和 RemoteDemo 搜索结果。从 repo 执行 `cd ../plain` 检查非仓库行为。远程状态显示原生 Files、Git、Search、纯文本和高亮预览可用，图片支持彩色缩略图，Kitty 未确认。本机插件独立于远端原生能力。这些样例供人工体验，本轮没有逐项操作其图形界面。
