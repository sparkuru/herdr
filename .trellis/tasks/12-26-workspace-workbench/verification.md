# 2026-12-26
MA 已核实首批四作业会话均为 Codex gpt-6.3-astra medium。herdr1226-baseline 原生 SSH 证据见 0050.01。herdr1226-receive 负责平台，herdr1226-tabs 导航，herdr1226-document 阅读器核心。

初始本机 apne3-ops-bastion-04 预览 0.9.5，默认服务和 hack4fun 默认服务均运行 0046，generation 1，Files、预览、Git、搜索、图片均报告支持。mba 为 ec2-i-ap-northeast-03，macOS 14.8.9 ARM64，默认服务运行 0046，缺 rg，仅字面搜索。windev-iidaro 为 DESKTOP-PNR0UK6，Windows 10 19045 AMD64，dev 的 PATH 无 herdr，无同名进程，能力未知。两端 repo 保留已暂存、未暂存和未跟踪文件。补建失效的本机 plain 软链接目标，四处新增 RemoteDemo-1226，含 BOM、冲突、无扩展名、零字节、8193 字节及空目录。

# 集成验收日志

master 953c60c5 加本轮工作区。仅在 hack4fun 上通过 hako remote 构建，禁用增量和 test/dev 调试符号。herdr-build.m1Xbo1qT 初轮失败含测试端释放时未处理 Detach、拖动期间失焦通知，修复捕获测试后 herdr-build.tRZMs3qm nextest b4658459-8b13-4be1-bc77-f58fb96f307c 的 209 项通过。过滤表达式见下文。

`test(workspace_files) | test(remote_workspace) | test(file_preview) | test(preview_) | test(activity_) | test(remote_search) | test(dock_) | test(native_transfer) | test(native_files) | test(context_menu) | test(endpoint_compat)`

上述快照 cargo build 复用旧主程序 029ccc93，缺少新增能力。wb1226-C62U49nH 的结果仅用于诊断。后续强制更新远端 src/main.rs 的 mtime 并检查产物标识。herdr-build.DK9mX0My 的 0.9.5 dev SHA-256 4de8345a601f1d12441bf779d98ee90598e73a0e1ff3fda17d1f5fdf042bdb99 已核对 watch、edit、transfer.batch、upload.tree。双方相同构建，隔离设备 /opt/herdr-workspace/lab/wb1226-PkCkklNk。该快照未含断线续传。Clippy 在 herdr-build.fiaZ5k2s 报手动 BOM 剥离和无用导入，原作业修正。herdr-build.I74WYi81 同步时续传模块尚在写入，不作为检查结论。

## SSH 交互
4de8345a 的双端哈希见 events.jsonl。以下记录保存在 .local/preview/workbench1226-HcUbyODB/integrated/。每次创建独立设备和原生 tmux 客户端，10/10 通过。summary.json 均确认 destroyed。没有使用用户的默认服务。
- workbench-wteulixw 导航 17 帧，workbench-svxa9j2x 大小写及定位到 61:4 共 15 帧，workbench-gyw3ohjg 非仓库、Git 恢复和 86×24 到 164×44 共 25 帧。
- workbench-i_9q1r4b 选词、复制、反向拖动、行选择、查找跳转、关闭还原输入共 29 帧。workbench-cyqs2yl7 滚动与地图 14 帧，workbench-tfop4ttb 菜单 19 帧。
- workbench-hm1i2q6b UTF-16 LE BOM 和 CRLF 摘要 18 帧，workbench-nk5th27t 正则替换和撤销 22 帧，workbench-cp7f3e_k 编辑 23 帧，17-saved、19-conflict、21-cancel、23-discarded 核对远端字节和草稿。workbench-5xq2ipk8 根与展开目录外部变更保持勾选 20 帧。
- 以上均为隔离 Linux 远端原生界面，复制反馈不能证明用户桌面剪贴板内容。

## 本地界面、撤销及监听

4de8345a 的 Linux 隔离本地界面在 integrated/local-workbench-*。浅色 _xlhkucg，ANSI 默认背景 _j6g6ffy，Ctrl 与 Shift 正向 dikqdzue、反向 xtdg_agr、单项 ujymr37_，编辑 qn4ini1o、刷新 va06iq8z 通过。透明度仅核对终端默认背景。切换时 j5839z45 探针把错误信息当按钮，改定位后 w9yd5aqm 暴露同代令牌轮换导致回到原目录也无法保存。明确保存时重新核对授权与版本，禁止在途换令牌。herdr-build.ckvTMowl 双端 dev 0.9.5 d4a3793e7765caa4651dfe4116c6ad6cd8610f7a8cb040fd0fb03171a32d3edf，wb1226-4PD7QnXY/local-workbench-bn1ueo6e 20 帧复测通过，B 保留原文件，A 仅保存一次。

profile-bkgklce4 报告字段 seconds 冲突已修复。profile-sr7tnvun 采样通过。根和一个展开目录使用一个 inotify fd 两项 watch，4.29 s 空闲目录访问 0，客户端和服务端各 0.01 CPU s，接口收发 742/408 B。一次修改可见 429.6 ms。400 次写入跨 4.27 s，10 次可见更新，子目录访问 20、根 0，观察延迟中位 98.9 ms、P95 249.6 ms。约 6 s 采样中服务端 CPU 0.50%，客户端 0.83%，服务端 RSS 68220→68232 KiB，客户端 70520 KiB，接口收发 3566/2872 B。16 KiB/s 后台下载两文件，前台输入 10 个样本中位 7.59→13.69 ms，P95 14.86→14.67 ms。含 tmux 观察与调度成本，非长期性能承诺。

## Linux 候选和兼容性

herdr-build.QCC1IPku。基于 953c60c5 的未提交源码，dev profile，CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0。0.9.5，协议 22，generation 1。主程序 e18e32e81b7407dae91fa67b85b7e1bd899bbb605973412f6571c208548a234c，测试 e4af52bcf9c5f16eb39d77cbeed9df9b5ae70ff7dffff1f17c2b8d2ea0559676。cargo fmt --check、Linux Clippy -D warnings 通过。Nextest c4de3cf1-96a4-40ff-af9d-d59c23ddef3f，4566/4566 通过，21 跳过，405.901 s。174 项 Python 维护检查通过。

wb1226-zt7CQJx2，工作站证据 reconnect/workbench-reconnect-*，六项通过，清理均 destroyed。9uvlr7lm 在 SSH 连接中断后保留内存草稿，r0lzwubc 外部变更拒写，fouphwgm Ctrl+Q 脱离后私有草稿重开 Ctrl+R 恢复，ip0b1jgb 基线变化拒绝恢复。与 953c60c5 的 2e5f874a 双向互通，afovv6h7 新客户端对旧服务只读，sviqdixd 旧客户端对新服务终端及预览正常。未修改冻结协议 fixture。

工作站 /home/wkyuu/cargo/repo/42-herdr/.local/preview/herdr 只更新仓库内独立预览，旧件 f8a14bced3076e20e07b3f13afa9c6bdd04cc0ac9df2731884b886cd2879e8c0 存放于同证据根的 preview-backup。apne3-ops-bastion-04 与 hack4fun 的默认安装及服务仍是 v0.9.5-sparkuru-patch-v0.4.6-0046，原生只读 status 均兼容，files、preview、git、search、literal_search、image 可用，未据此推断新增能力。本地 server_binary_stale=true，restart_needed=false。SSH 端图片像素能力未确认。

## 三平台实机

herdr-build.HA02ymDt 使用同一工作区源码、锁定依赖和仓库交叉构建入口，dev 无调试符号及断言，目标 aarch64-apple-darwin、x86_64-pc-windows-msvc，程序均为 0.9.5。后续只改测试 lint 和故障脚本。Windows ConPTY 包摘要 9382ad7becb7e4d84e300578d8e4f4df28f43d979d9055d978c42913c47e0e9d。两个 cargo 均 Finished，末尾通配摘要因同步打包产生 bundle 目录导致外层命令退出 1，改为明确文件名重核四件并对照目标机。Windows 包 tar 摘要 f8abd2b0126a8ee37c7237b55b32f4650807667fd0affd981a8fb58ffbf0fdd2。

|系统|主程序 SHA-256|设备测试程序 SHA-256|
|---|---|---|
|macOS|af4dd51118eb66ed477aca3409fb06c17802265280c51a4c5d8ce8c9da278268|95102a03c518b6d8915955e39a08e02748ba09810cba57d0f0ab309744cdd20c|
|Windows|ee46a8cf8e3cce08e56b5455b858a4b85a1de593f146ccb0fecb9d51838dd0b6|fb3bd094fe8f526cce208e6b29a9103b9f2e37202290db04e6d0344fe83f4e09|

临时机目录分别为 /tmp/herdr1226.ADKiFY39 和 C:/Users/dev/AppData/Local/Temp/herdr1226-01a2b058。主程序 herdr3 和 preview/herdr.exe 在各自 HERDR_HOME=new-home 下以 workbench1226 单独运行，从未启动到运行、pane list 空、正常停止并确认 not_running。两端均报协议 22、generation 1，Files、预览、图片及字面搜索可用，无完整搜索。Mac 有 Git 和 live_handoff，Windows 两者均无。日志 mac-status、win-status。平台、Stage、remote_workspace_edit 测试 Mac 32/32，Windows 31/31，见 mac-native.log、win-native.log。

matrix3/ 中 l、m、w 对应 Linux、macOS、Windows，先客户端后服务端。ll lm lw ml mm mw wl wm ww 各有 .client 和 .server，18 端均 1 passed，每组 155 请求。单次凭据经标准输入，跨机 SSH 回环转发，同机直连。采用测试构造的窗格和连接，实际执行 File Worker、Channel、Stage、平台文件和保存逻辑。零字节、8192、262161 B、嵌套与空目录、中文空格和特殊字符、冲突和取消、暂存清理、丢弃提交应答后只发 Result、过期基线拒写和重新打开 21616 B 均通过。每组一次编辑提交一次结果查询。没有以复制工具代替业务传输。未覆盖每组完整 SSH 启动和 TUI。

## 检查闭环

QCC1IPku 的 just check 在 Windows lint 报两项错误，测试构造器无用 mut 与测试模块位置。原作业修复后 herdr-build.ti8mWecR 按剩余步骤重跑 fmt、windows-lint、docs-contract-test（7/7），均通过。未重复 Linux 全套。5 项官方发布流程按 fork 规则跳过。日志 check1226.log、remaining.log、mac.log、win.log。

## 两台目标机的实际界面

另用正常 SSH PTY 在候选主程序内启动 wb-native1226，不使用包装器。拒绝从原环境复制配置，跳过集成安装。macOS 的 /tmp 是软链接，初次迁移路径检查拒绝。改用同一目录的真实路径 /private/tmp/herdr1226.ADKiFY39/new-home。两端从正常 Shell 执行 hostname 和 pwd，再在会话中自行进入各自 samples/repo。两端 pane list 均核实为 w1:p1，终端分别为 term_663822ba0cf821 和 term_6638229533cd21。Ctrl+B q 脱离后核验进程归属，server stop 后 status 都为 not_running。

- macOS 135×36。点击 WORKSPACE，Git 出现并显示 AM 和 A。展开目录打开 editor.txt，点击状态栏进入编辑，Ctrl+F 搜索 RemoteDemo。首行末加入 -probe，Ctrl+S 显示 Saved，实读 SHA-256 为 86d79a95274b5b120b5c1ee14cfa1861479e6085ac0c6587c3a570aacdaf7869。Ctrl+Z、Ctrl+S 还原为 ad3d7e231b72bfe6bf28f5362fb87d9db0ede9e6c0df1eabdb84774dfb83fa6a。见 mac-tui.ansi。
- Windows 80×24，ConPTY PowerShell，SSH 输入未送达鼠标点击。Ctrl+B u 打开工作区，方向键展开、Enter 打开，中文和 Emoji 可见，窄窗口软换行。解包时两个样例目录名被本机 tar 按错误代码页写入，核对码位后只修正这两个目录名。监听自动刷新为“目录 空格”，两个 boundary.bin 均为 8193 B，摘要 b1fb0079828ab653919011a9f8cfdd3704387eb08e1dc971155b33c03e0da1ef。见 win-tui.ansi。Windows 编辑保存证据来自独立文件测试和矩阵，未走鼠标保存。两端直接终端日志为去除 OSC 后的增量帧。


## 大文件及执行单

e18e32e8，Linux 同构建隔离 SSH，限速 1024 KiB/s，8 MiB 随机二进制加 7 B。下载 limits/continuity-0vw8n10v，SHA-256 8f7b205461753c7dfb86b0602c58226738942ef205e399e837fa4c56004325a0。上传 limits/continuity-e31xh_o1，SHA-256 84e1e29df84a8e333e75b0620357d90089861fd7a04cd10cb5fa4b161a1b617b。两边 large_verified、8 项 checks、两项勾选均为真。B 中第一项尚未发布，返回 A 后两项均正确，来源不变，无临时打开文件。9 个中转二进制或包已核对后移除，见 transit-sha256.txt。

Catrice 任务 herdr1226，以下作业均有 herdr1226- 前缀。MA 统一接口、独立远端运行和复核，SA 负责实现、测试和返工。
- baseline 基线及大文件，ownership 批次授权，selection 多选拖入，supervisor 进程，reattach 接管，resume 续传，fault 断点和故障注入。
- receive 平台文件，upload-tree 目录清单，matrix 真机通道，io-fault 权限和限额，file-api 编辑请求，save 平台保存。
- tabs 工作区导航，document 文档与布局，reader-input 交互，watch 系统监听，watch-api 订阅，ui-probe 原生终端与草稿，profile 监听、输入和阅读器计时。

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

## 提交前检查与构建核对

基线 953c60c5。将本轮涉及的 Cargo.toml、build.rs、src、tests、docs/next 文件逐个与 hack4fun 的 Linux 预览构建 37vV8462、全套检查 PhJtHHec 和 Windows 补检 QpaE77Yr 比较 SHA-256，均一致。验收脚本单独同步至隔离实验目录。证据目录为 `.local/preview/close-GyhleDVn/`，含 code.sha256、close-check.log 和 close-rest.log。

- PhJtHHec 运行 `just check`。fmt、Linux 全目标 Clippy、Nextest ee9bec72-4533-4336-bdb4-e58260c8c1b1 4571/4571 通过，21 项跳过，408.595 秒。Python 维护 174 项、UI 架构 6 项、集成资产 18 + 9 + 28 项通过，缺席的上游发布工作流按 fork 约定跳过 5 项。
- 首次命令在 windows-lint 找不到 libc.txt 并以 1 退出。在 QpaE77Yr 隔离快照中将 SDK 配置目录链接到已有 target/sdk1226/windows-cross，分别完成 `just windows-lint` 和 `just docs-contract-test`（7/7）。无新 SDK 下载或授权变更。未重复运行已通过的套件。
- 独立渲染基准的原生图片 CoW 项仍受文件系统限制，上述工程检查不包含该基准。保留早期失败记录。
