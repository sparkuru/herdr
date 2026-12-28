# 现场与验证

基线 7af52c10，叠加 12-28-unified-theme 已验收的未提交改动。保存初始 src 快照与 diff 到本地 .local/desktop-recovery，复查时按快照区分两个任务。

## 现场及风险评审

- 录屏 00:06–09 新建 Space 被拒。本机 apne3-ops-bastion-04 上 PID 578949 监听 .herdr-dev/run/herdr.sock，/proc/578949/exe 指向旧预览文件并带 (deleted)。其配置诊断不认识 theme.mode。新客户端 PID 970445。清除继承的 socket 覆盖后查询开发端，workspace list 和 server terminals 都为空。正式服务使用独立的 .herdr/run/herdr.sock。
- 在 lab-aio (hack4fun) 单独启动旧版 0.9.5，原子替换独立副本。旧进程仍存活，workspace create 确认返回 workspace_create_failed 和 ENOENT。旧端无托管窗格时 server handoff 拒绝并保持原服务，随后只关闭该测试会话。
- 运行时边界：保持同一映像启动私有 helper，不执行替换路径上的不匹配版本。升级前已运行的旧端不能靠替换文件获得修复。仅在确认无工作区和无托管终端时维护本机旧预览。正式版和 SSH 默认服务不参与维护。
- 客户端边界：预览及错误引导均在客户端。保留 endpoint generation 1、终端内背景和自定义颜色，实际样例和保存回退用独立会话验证。关注重复绘制、短窗口、焦点与 hit testing。

| catrice 作业 | 所有权 |
|---|---|
| desktop-recovery-runtime | Linux PTY supervisor |
| desktop-recovery-config | 配置读写和主题解析 |
| desktop-recovery-picker | 选择器交互、预览、主题设置 |
| desktop-recovery-canvas | 空白区域、入口和 Files 空态 |
| desktop-recovery-notice | 旧端拒绝与配置诊断 |
| desktop-recovery-sample | 主题列表和预览面板的绘制与命中 |

## 远端实测

- 使用 catrice 指定 OpenCode，六项实际均为 opencode-go/iceman-contributor-free，默认强度。MA 负责联调、远程验证与文档。
- hako remote 在 hack4fun 编译 Linux x86_64。配置参考检查通过，文档 7 项通过。维护脚本 174 项、热路径架构 6 项、集成资产 18 + 9 + 28 项通过，fork 缺省跳过 5 项上游 workflow。
- 第一份可运行快照 herdr-build.le4oTfST，开发构建 0.9.5。运行中替换独立副本，原进程 PID 4043514 的路径已带 deleted，磁盘文件哈希前缀 e167e24a，创建后 w1:p1 在线，PID 4043781 的 helper 与原进程哈希均为 83e237979d41，同路径新版未被执行。此前旧端相同操作报错。
- 真实 tmux 120×40，在空的旧端重现录屏。中央第 21 行显示 New Space，Files 提示居中。点击后真实 herdr 路径的拒绝被翻译成 Server binary replaced 并显示重新启动建议，配置警告带 endpoint 前缀。用另一个 basename（legacy）时保留原报错。正常有窗格时，关闭最后一个工作区会自动补建，因此单独使用无法启动 helper 的旧端来验证空态。
- 新端键盘预览 Esc 在 shell 稳定后 ANSI 逐字节恢复。鼠标选择 Auto、透明、Light，Enter 后重开保留，独立配置文件记录 dark_name=rose-pine、light_name=rose-pine-dawn 与 transparent=true。只读配置保存失败时文件不变，设置仍可操作。
- 首次全量 nextest 并发为 6，多服务测试耗尽容器的 256 个进程名额。第一个错误发生在 deferred.rs:40，系统返回 EAGAIN。该轮 4445 个执行失败，随后同容器的 rustc 也无法启动。这一轮作废，重新在独立容器以 3 路并发和 1024 个进程上限验证。首轮 Clippy 另发现 next_norm 无效循环，已修改。
- 快照 herdr-build.quFZGNO2 全量 nextest 运行 4788 项，4785 通过，3 失败，另跳过 21 项。修正实色分隔测试的透明开关。主题名和透明度两项热重载失败改为首次编辑保存全部草稿，同时更新 Esc 的回退基准。另调整小屏样例底色和尺寸。最后一轮仅重测相关范围。
- 同一快照 just bench-render-scale 在 ext4 通过 7 项。原生图片源保留依赖 CoW，在临时 Btrfs 挂载中运行原 release 测试程序，断网容器内 1 和 15 窗格保留源成功，1 项通过后卸载。后续调整未改变这些基准使用的常规绘制路径。

## 120×40 客户端合成耗时

以 12-28-unified-theme 为对照。1 → 15 个有内容的窗格，单位 µs。日志分别位于 .local/theme-validation/final-scale.log 和 .local/desktop-recovery/{desktop-scale,cow}.log。

| 场景 | 前版中位数 | 当前中位数 | 前版 p95 | 当前 p95 | 15 窗格中位数变化 |
|---|---:|---:|---:|---:|---:|
| 后台工作区 | 401 → 426 | 393 → 432 | 460 → 472 | 433 → 439 | +1.4% |
| 前台分屏 | 442 → 443 | 448 → 450 | 477 → 509 | 452 → 455 | +1.6% |

## 最终验证与现场恢复

- herdr-build.6mq9hCNC 的 627 项 client::shell、theme、onboarding 测试中 626 项通过，含上轮 3 项失败。新增的方向键测试从 dracula 而非首个主题起步导致失败。此后仅改 tests/input.rs，显式从首个主题上移一步，断言跳过两个禁用行，焦点到透明开关且预览不变。herdr-build.4iY1ZsDK 定向 1/1 通过。两轮 fmt 检查、Clippy -D warnings 通过。未再重跑全套。六项 catrice 复核通过，git diff --check 通过。
- Linux x86_64 预览来自 hack4fun 的 herdr-build.6mq9hCNC，target/debug/herdr 去调试符号，版本 0.9.5，SHA-256 e32db568836cebf2b15fe0753744f524ded9959cef05e99d9fdbdcf578f4ffeb。SSH 独立命名会话与独立配置下实测 118×36 预览 kanagawa-lotus，已保存 rose-pine-dawn，Esc 前后 ANSI 捕获相同。72×18 保留选择和应用、取消提示。测试会话已关闭。未手动切换真实宿主桌面外观。
- 原预览已备份，仓库入口按哈希指向构建。核对旧 PID、已删除映像、开发 socket 和空工作区及终端列表后仅停止旧开发服务，空客户端已退出。原生默认开发服务新 PID 1248095 的映像哈希与预览一致，config check 通过。未改个人配置及正式安装。两端正式版 v0.9.5-sparkuru-patch-v0.7.0-0070 正常运行，开发端及远端默认服务协议 22、endpoint generation 1，均无需重启。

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
也可以新建 Space 验证终端打开。主题用空格切换控件，在 Auto 下可分别预览 Dark 和 Light，透明开关独立。

在目标机器的空闲终端先运行 `hostname` 和 `pwd` 确认位置，再手动进入样例。远端 hack4fun 使用下列入口。

```sh
cd /tmp/HERDR_PREVIEW_FILES
```

本机 apne3-ops-bastion-04 使用下列入口。

```sh
cd /home/wkyuu/cargo/repo/42-herdr/.local/preview/files/repo
```

两端已检查 repo 的暂存、未暂存和未跟踪文件以及非 Git 的 plain。打开 WORKSPACE 查看 README.md、Git 变更和 RemoteDemo 搜索结果。从 repo 执行 `cd ../plain` 检查非仓库行为。远程状态显示原生 Files、Git、Search、纯文本和高亮预览可用，图片支持彩色缩略图，Kitty 未确认。本机插件独立于远端原生能力。这些样例供人工体验，本轮没有逐项操作其图形界面。
