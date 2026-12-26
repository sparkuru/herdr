# Workspace 工作台交付报告 · 2026-12-26

基于 master 的 953c60c5 和本轮工作区源码。用户随后授权验收、提交与归档。保留原有安装和默认服务，不推送或发布。[原始要求](request.md) · [逐次构建、失败与验收记录](verification.md) · [连续性验收](../12-21-0050-continuity-acceptance/verification.md)。

## 任务与结论

本次归档范围为 0050 父项及七个子项、工作台父项及四个子项，共 13 项。Files 监听的验证已完成，同任务下的本地文件复制仍待规划，保留该任务。下表的“通过”仅对应列出的验收范围。12-21-remote-ssh-auth 保持 in_progress，12-21-remote-terminal-image-preview 保持 planning，未纳入交付。任务上下文均登记了 implement 与 check。

|任务|实现和验证|
|---|---|
|12-21-workspace-transfer-continuity|0050 父项，按以下七项记录|
|0050.01 continuity-baseline|已复现。旧版单连接，首文件写了 8192 B 时切到 B，回来后两项勾选和历史丢失，上传下载都没落盘。只隐藏时可以完成。|
|0050.02 transfer-ownership|已修复。批准批次独立于浏览器，冻结来源和目标。A → B → A 早回、晚回、取消及真实换根双向验证通过。第二项完成，B 无误写。|
|0050.03 files-selection|本地和远程复选框，Ctrl 切换、Shift 反向及正向范围、分来源恢复。Linux 实际 Bash 接收单项和多项绝对路径，树序和引号边界正确，无 @ 和回车。只向原 Unix 窗格投递，非 Unix 不承诺 Shell 引号语义。|
|0050.04 pty-supervisor|Linux x86_64 可选，每个受管 PTY 独立持有进程。6/6 进程测试，控制权、背压、子进程、回放、拒绝旧控制者及回收。1 MiB 窗口、30 秒租约，脱离最多保留 24 小时。单进程观测 RSS 约 17 MiB，含共享页。|
|0050.05 runtime-reattach|Linux 4/4。交接、提交前失败回滚、确认丢失和崩溃接管。原 PID、TTY、变量、尺寸、持续输出和单次输入均有独立断言。默认仍直接持有 PTY，新启服务需 HERDR_PTY_SUPERVISOR=1 才启用。|
|0050.06 transfer-resume|双 Linux 端协商，原 SSH 目标重新授权，按任务身份、版本、临时文件及 SHA-256 前缀核对。需回到原 Files，记录有效期一小时，发布需额外暂存空间。无法确认即停止，不恢复 Stage。|
|0050.07 continuity-acceptance|Linux 上传和下载分别通过客户端退出、服务崩溃、主动交接、来源变化、取消、过期、提交回执丢失，合计 14 项。崩溃样例服务 PID 196 → 634、Shell 仍为 348，前缀 32768 → 49152 B。有效成功场景每个文件只发布一次。另补测 12 项，三种时机、三种故障及两个方向共 18 个组合通过，见[故障时机验收记录](../12-21-0050-continuity-acceptance/verification.md)。|
|12-21-workspace-files-watch|仅完成监听部分。可见根与展开目录合并刷新，旧事件和旧授权隔离，手动刷新保留。Linux、macOS、Windows 使用各自原生机制。Linux 本地和 SSH 及 Windows 实机看到了外部变更。桌面复制与文件 Copy/Paste 保持规划。|
|12-26-workspace-workbench|工作台父项，汇总三平台集成及边界|
|native-receive|三平台收发、目录、暂存、安全发布和冲突处理。九组实机文件通道通过。|
|workspace-tabs|取消一级 SEARCH，WORKSPACE 内 Files、Search、Git。非仓库隐藏 Git。保留 HERDR 并排、Pin、Refresh、Transfers。Linux 真机远程及本地界面通过。|
|document-reader|原生 Ratatui 文字视图。Linux 实测选择、查找、替换、定位、缩略图和菜单，Mac 与 Windows 实测展开、打开和显示。|
|safe-save|本地和远程版本化编辑。Linux 与 macOS 实测 TUI 保存，Windows 在文件系统和原生协议测试中保存，未验证鼠标保存。|

## 实现与风险边界

- `src/client/file_connection/{ownership,recovery,watch,edit}.rs`、`src/client/remote_browser/`、`src/server/headless/files/` 和 `src/protocol/files/` 负责授权、监听、排队、历史、回执与重连。已批准任务不跟随新焦点，新勾选不改变原队列。递归上传先 Scan 再确认。Stage 独立。旧端禁止借新字段假装成功。
- `src/platform/workspace_files/` 隔离文件句柄、路径与发布。普通接收不覆盖。macOS 固定父目录，Windows 防止重解析并按句柄发布。首次 Windows 发布遭遇共享冲突，修正后在实机通过。Linux 用权限拒绝和 RLIMIT_FSIZE 等效写入故障验证四个方向组合，未填满真实卷。UNC、保留名、链接等含自动化验证，未实际连接任意网络盘。
- `src/client/shell/file_preview/`、`src/client/draft.rs` 和 `src/remote_files/edit.rs` 分离文档、布局、选择、搜索、保存与草稿。软换行不重复行号，差异双行号，选区复制原文。单击定位、双击选词、拖选正文或行号，先点击阅读器取得键盘焦点。Ctrl+F 查找，Ctrl+H 替换，Ctrl+G 跳转。支持大小写、全词、正则、单次及全部替换、缩进、撤销和重做。底栏可选自动识别、纯文本或手动语言，切换不改文件。宽屏支持 Minimap，窄屏优先正文。搜索上限 4096 个结果。
- 保存要求完整且不超过 64 KiB，UTF-8 或 UTF-16 LE/BE，可有或无 BOM。重新解码和保存转换分开，按原始换行及编码核验。GBK、任意代码页、截断、二进制、差异和无法安全保留元数据的文件不开放无损覆盖。Unix 要求受控目录、单链接和受控写权限。先将旧件排他移入同目录私有暂存，再复核后发布，期间路径可能短暂不存在。抢占时保留旧件供恢复。Windows 依赖可用的 NTFS 事务，不支持则拒写。
- 失败保留缓冲区。重连后需重新授权，版本变化拒写。SSH 中断期间 Ctrl+Q 可退出并保留私有草稿，重新打开同一文件后 Ctrl+R 核对并恢复，再手动保存。没有自动重放未知提交。实际 A → B → A 发现过授权轮换问题，修复后仅原文件保存一次。
- `src/platform/pty_supervisor/`、`src/server/headless/{reattach,lifecycle}.rs`、`src/terminal/runtime.rs`、`build.rs` 和 `tests/{pty_supervisor,live_handoff}.rs` 处理独立控制权与故障测试。没有跨主机进程迁移、系统重启存活或离线自动执行。
- generation 1 核心 codec 与 fixture 保持原样。增量能力包括 files.transfer.batch.v1、files.transfer.resume.v1、files.path.batch.v1、files.upload.tree.v1、files.watch.v1 和 files.edit.v1。953c60c5 旧服务配新客户端可读不可编辑，旧客户端配新服务可用终端和预览。缺失能力不阻断连接。

## 构建、服务与实机矩阵

MA 用 HAKO_REMOTE_HOST=lab-aio 和 HAKO_REMOTE_HOSTNAME=hack4fun 经 ./hako remote 执行编译和工程测试。未在工作站编译或运行测试。三端开发版本均显示 0.9.5，协议 22、generation 1。以下为短摘要，完整 SHA-256、失败重试和构建目录见 [verification.md](verification.md)。

|系统|构建来源与候选|实际状态|
|---|---|---|
|工作站 apne3-ops-bastion-04|从 hack4fun 取回 e18e32e8，放在 .local/preview/herdr|只读查询。默认服务仍是 0046，server_binary_stale 为 true，restart_needed 为 false。|
|lab-aio / hack4fun，Linux x86_64|herdr-build.QCC1IPku，e18e32e8。早期隔离交互 4de8345a，恢复 d4a3793e|默认 0046。默认服务与工作站均兼容，报告 Files、预览、Git、搜索、字面搜索和图片。全新能力在隔离设备验证。|
|mba / ec2-i-ap-northeast-03，macOS 14.8.9 ARM64|herdr-build.HA02ymDt，af4dd511|默认 0046。隔离候选支持 Files、预览、图片、Git 和字面搜索，缺 rg。|
|windev-iidaro / DESKTOP-PNR0UK6，Windows 10 19045 x86_64|herdr-build.HA02ymDt，ee46a8cf，附固定 ConPTY|默认 PATH 无安装，未见运行服务，能力未知。隔离候选支持 Files、预览、图片和字面搜索，无 Git 及完整搜索。|

|客户端 → 服务端|Linux|macOS|Windows|
|---|---|---|---|
|Linux|ll 通过|lm 通过|lw 通过|
|macOS|ml 通过|mm 通过|mw 通过|
|Windows|wl 通过|wm 通过|ww 通过|

Linux 另跑 8 MiB 随机文件加第二文件，上传和下载切换 Workspace 后两端大小、摘要、两条历史及清理全部通过。见 limits/continuity-0vw8n10v 和 limits/continuity-e31xh_o1。已移除工作站九个中转副本并保留 transit-sha256.txt。

矩阵每组 155 次请求，服务端与客户端均执行于对应真机。测试专用回环通道在跨机时走 SSH 转发，使用真实收发、Stage、编辑处理器和磁盘。文件包括零字节、8192 B 边界和 262161 B 多块二进制，还有中文、引号、空格、嵌套及空目录。核对冲突、取消、目录结构、大小、摘要和 Stage 清理。编辑成功应答被丢弃后只查结果，确认一次提交和一次查询，旧版本再次写入被拒绝。每组均有双端日志。矩阵不涵盖九种 SSH 自动引导与桌面鼠标组合。

## 证据与回归

工作站证据根为 `.local/preview/workbench1226-HcUbyODB/`，保留成功及失败记录，受 Git 忽略。以下为相对于该目录的路径。

|证据|可复核内容|
|---|---|
|baseline/、integrated/continuity-*/|切换前后、勾选与进度、目标文件摘要和历史|
|integrated/workbench-gyw3ohjg/|Git 隐藏及恢复，86×24 与 164×44 对比|
|integrated/workbench-tfop4ttb/13-languages.txt、18-encodings.txt|手动语言菜单、恢复自动识别、编码菜单|
|integrated/workbench-cp7f3e_k/17-saved.txt、19-conflict.txt、21-cancel.txt、23-discarded.txt|实际保存、冲突、保留及放弃|
|integrated/local-workbench-*/、integrated/profile-sr7tnvun/|Bash 参数记录、浅色和默认背景、监听与延时|
|recovery/recovery-_4soyp0u/events.jsonl、recovery/recovery-83rpbbyf/|上传及下载实测丢回执，不重复发布|
|reconnect/、limits/|SSH 断开、恢复草稿、混合版本、权限与写入故障|
|matrix3/*.client、matrix3/*.server|九对文件通道两端的 SHA-256、冲突及确认次数|
|mac-tui.ansi、win-tui.ansi|独立原生终端的增量输出，去除 OSC。Windows 用键盘打开，中文目录解包修正后实时更新|
|mac-native.log、win-native.log、mac-status、win-status|平台测试、隔离服务运行时能力|
|check1226.log、remaining.log、mac.log、win.log|完整工程检查的原始失败、修复后剩余步骤及交叉构建|

Linux 组合过滤 209 项，后续 143 项。完整 just check 中 fmt、Linux Clippy、Nextest 4566/4566（21 跳过）、174 项 Python 维护和其余维护检查已过。官方发布工作流缺席，按 fork 规则跳过 5 项。Windows lint 的无用 mut 和测试模块顺序修正后，补跑 fmt、Windows lint 及文档契约 7/7 成功。没有把首次 just check 记成一次全绿。Mac 原生 32/32，Windows 原生 31/31。

实测监听 4.29 秒空闲时目录访问 0，根和展开子目录共一个 inotify fd 两个 watch。400 次写入时 10 次可见更新，P95 249.6 ms，根目录读取 0、子目录读取 20。服务端和客户端平均 CPU 约 0.50% 与 0.83%。后台限速下载时 tmux 输入可见延迟中位数 7.59 → 13.69 ms，P95 14.86 → 14.67 ms，每种 10 个样本，不能据此保证长期延迟。

## 最新 Linux 预览与回归

本轮后续验证使用 herdr-build.37vV8462 的 0.9.5，SHA-256 为 `6663af3f4e5160c3f9e46694b9dcf54016105479168334d507f23d670850693b`。上面的版本表记录初验快照。[Search 回归](../12-26-workspace-tabs/verification.md) 包括 Linux 终端帧及 macOS、Windows 各 10 项原生测试。[阅读器回归](../12-26-document-reader/verification.md) 包括路径、选区、状态栏、短文小地图、行号线和末行居中。本轮阅读器视觉调整在 Linux 执行了终端验证。

最终提交检查见[提交前检查与构建核对](verification.md#提交前检查与构建核对)。

## 使用预览

请在工作站新开独立终端，避免嵌套 Herdr。每条命令可单独执行，无需启动脚本或预先切目录。

只读查询远端。

```bash
/home/wkyuu/cargo/repo/42-herdr/.local/preview/herdr --remote lab-aio status
```

连接远端。

```bash
/home/wkyuu/cargo/repo/42-herdr/.local/preview/herdr --remote lab-aio
```

本机体验。

```bash
/home/wkyuu/cargo/repo/42-herdr/.local/preview/herdr
```

在目标机器的空闲 Shell 先分别运行 `hostname` 和 `pwd`。核对后，远端用 `cd /tmp/HERDR_PREVIEW_FILES`，本机用 `cd /home/wkyuu/cargo/repo/42-herdr/.local/preview/files/repo`。在 repo 执行 `cd ../plain` 可查看非 Git 行为。在 WORKSPACE 里看 README.md、Git 已暂存/未暂存/未跟踪三类文件，搜索 RemoteDemo。新样本在 RemoteDemo-1226 下，用 editor.txt、bom.txt、no-extension、conflict.txt 和“目录 空格”分别验证文字、文件变化与传输。用户已有文件和后台面板不作为测试输入。

默认的 0046 服务不会因为启动新版客户端自动升级。只有协商到新增能力才出现相应操作。本地配置的插件可能优先处理文件，远端按原生服务能力显示。希望确认新版 Linux 本地服务时，可另开独立终端使用以下专用命名会话，它与默认服务隔离。

```bash
/home/wkyuu/cargo/repo/42-herdr/.local/preview/herdr --session wb-preview-1226
```

要连接已经启动的新版远端编辑验收会话，可在工作站独立终端执行以下命令。如果该临时服务已停止，请先确认实际运行版本，默认安装不会自动获得编辑能力。

```bash
/home/wkyuu/cargo/repo/42-herdr/.local/preview/herdr --remote lab-aio --session reader-eof-4zyx
```

在 Mac 自己的独立终端运行以下已验收的隔离版。若遇迁移提示，选择不复制日常数据。

```bash
HERDR_HOME=/private/tmp/herdr1226.ADKiFY39/new-home /private/tmp/herdr1226.ADKiFY39/herdr3 --session wb-native1226
```

Windows 在目标机 PowerShell 中运行以下独立命令。

```powershell
cmd.exe /d /c 'set HERDR_HOME=C:\Users\dev\AppData\Local\Temp\herdr1226-01a2b058\new-home&&C:\Users\dev\AppData\Local\Temp\herdr1226-01a2b058\preview\herdr.exe --session wb-native1226'
```

两机仍先确认 hostname 和 pwd。Mac 样例为 `cd /private/tmp/herdr1226.ADKiFY39/samples/repo`，Windows 样例为 `cd C:\Users\dev\AppData\Local\Temp\herdr1226-01a2b058\samples\repo`。均有相邻 plain。两条专用命令仅设置 Herdr 自身的隔离数据目录和会话，不改变 HOME 与 SSH 设置。临时目录可能随系统清理失效。

## 资源、文档和提交

自动化测试容器按设备身份核验后销毁，早期跨平台测试会话已停止。为用户保留 lab-aio 独立验收会话 `reader-eof-4zyx`。默认 0046 服务不支持版本化编辑。保留隔离样例、候选二进制、构建快照及证据以便复核，未全局清理构建缓存。仓库原预览保存在证据目录 preview-backup。终端默认背景已验，桌面合成器透明度、系统剪贴板的最终内容、Windows 原生桌面鼠标和真实 Kitty 像素显示未独立确认。未测试平台的结果不从 Linux 外推。

规范变更见 `.trellis/spec/trellis-plus/architecture.md` 与 `native-uiux.md`，以及 `.trellis/mainline.md`、各任务 verification.md 与开发日志。未发布文档为 `docs/next/website/src/content/docs/` 下英、日、简中 persistence-remote.mdx 和 plugins.mdx。未改已发布文档、更新清单及稳定版技能。

共享注册点、测试和相互依赖的工作台功能随同一次实现提交交付，归档和开发日志分开提交。用户已同意本轮提交标题。

## 优化版性能与未通过项

hack4fun 仅基准容器临时使用 8 GiB，未修改 hako、工作站或长期限制。4 GiB 首次编译被 SIGKILL，0M5IbDxs 复用了没有 Supervisor 标记的旧构建脚本，故改在 F8sqCnIO 刷新 build.rs 并核对 cargo:rustc-cfg=herdr_pty_supervisor。fjJxXMkD 继承同一 release 测试程序 4f6f7a7594fb1ba41c43b5ea463baabdec28cfb102730c3659811300d48560b2。证据为 scale-fresh.log 和 reader-final.log。

|120×40 合成中位耗时，微秒|1 个填充窗格|15 个|倍数|
|---|---:|---:|---:|
|后台工作区，每区一窗格|1039|994|0.96|
|同一工作区活动窗格|1047|1149|1.10|
|后台，宿主隐藏|993|1018|1.03|
|后台，宿主可见|1313|1312|1.00|
|活动，宿主隐藏|976|1075|1.10|
|活动，宿主可见|1285|1378|1.07|

120×36 阅读器计时通过。64828 B 文档有 3686 个高亮区段，打开 0.290 ms，首帧布局绘制 1.664 ms，重新着色、搜索、缓存滚动、缩略图拖动平均分别为 0.070、0.129、0.157、0.148 ms，关闭 0.002 ms。2096674 B 本地只读预览共 40558 行，跳过语法分析，打开 3.538 ms，首次布局绘制 47.277 ms，搜索、缓存滚动、缩略图拖动均值分别为 0.565、0.178、0.148 ms，关闭 0.027 ms。大预览首次布局可能出现可感知停顿。

**just bench-render-scale 整体失败，7 项通过、1 项失败。** 原生图片 native_file_render_scale_profile 要求 CoW 保留源文件，src/server/headless/tests/native_graphics.rs:1061 检测到解码回退。远端容器 /var/tmp 使用 cp --reflink=always 实际返回 Operation not supported。与历史基线一致，保留断言，未将回退计作成功。需要支持范围克隆的 Linux 文件系统才能取得该项数据。

Catrice herdr1226 已 end，20 个作业共 50 轮，均实测 Codex gpt-6.3-astra、medium，各作业末轮均通过独立审阅。该结果不改变上述工程基准的失败状态。
