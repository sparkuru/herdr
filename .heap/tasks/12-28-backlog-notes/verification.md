# 随手记与 Panel 阶段验收

2026-12-29，批次 herdr1229，MA 独立验收。OpenCode 实际使用 opencode-go/deepseek-v4.1-flash，强度 default。职责及实现边界见 implement.md。未提交、归档、发布、更新安装或连接现有 Herdr 服务。

## 自动化

- lab-aio / hack4fun，Linux x86_64，hako remote 隔离快照。默认内存不足后，在同一远端快照和缓存锁下用临时 9 GiB 容器，关闭 test/dev 调试符号，默认单线程。未在本机编译或测试。
- .local/herdr1229-notes4.log 至 notes6.log 记录专项迭代。修复键盘焦点、窄屏、草稿保存、Markdown 字节范围及多文件草稿断言。最后一轮源码与格式化结果核对一致。
- .local/herdr1229-ci.log 记录 just ci。fmt 和 Clippy -D warnings 通过。nextest 一次运行 25 个二进制，4972 通过，21 跳过，含前述修复。维护检查 Python 174 通过。随后 Bun release-workflows.test.ts 无细节返回非零，just ci 整条命令未成功。
- .local/herdr1229-remaining.log 记录重新准备 hako 环境后单独重跑失败步骤及剩余步骤。fork 无上游工作流，Bun 5 跳过、0 失败，初次退出原因未确定。hako wrapper 通过，UI 热路径 6 通过，集成资产 18 + 9 + 29 通过，文档契约 7 通过。git diff --check 通过。
- 交互测试使用合成客户端和独立临时目录。覆盖入口、终端尺寸、焦点、窄屏、分屏、切换、选区、受限插入、文件草稿、冲突、断线、原子追加和回收重读。未做真实本机与 SSH 多客户端桌面、进程重启、主题或用户交互验收。新增布局按客户端和可见 Panel 处理，未在逐窗格热循环增加正文处理。未跑性能基准或 Windows 检查。

## 未完成的联合验收

12-28-markdown-backlog 父任务仍依赖本任务。自动审批拒绝持久身份及移动响应映射派工。当前 T 按 Workspace 的持久 key 和本地 Tab 编号定位，跨 Workspace 时不自动随行。旧非空 T 在下次服务端对账时进入回收区，记录发现时间。不能将其作为移动成功或精确删除时间的验收证据。

后续建议单独授权仅在明确成功的 Tab 移动后处理独立笔记归属，不变更原有快照身份。隔离验证同名不同对象、失败/回滚、目标已占用、多客户端并发、重复或迟到响应、重启及回收。无法确认时保留源正文，不覆盖目标，不猜测。

## 追加授权后的验收（取代上文迁移暂停结论）

用户明确授权成功移动后更新独立笔记归属。已核对 TabMoveV1 的 API 与客户端入口，同工作区无变更和失败均不迁移。仅成功且 changed=true 时移交确切来源键和目标键，后台按移动受理顺序原子更新本端 notes.json，保留版本和正文。W 不迁移，原 Workspace 若消失按回收规则处理。歧义和目标占用不覆盖，孤立非空正文下一次对账时转回收。忙碌读取最多延迟重试三次。自动审批拒绝将全部读写重构成新统一队列，未做该改动。

- 新 hako 快照在 hack4fun 运行。moven1 86/87，测试样本错误导致来源提前回收，修正活动集合及对账时间。moven2 连同服务端回归 341/342，唯一失败是测试截断 Tab 后公开映射残留。改为全新单 Tab 样本，保留一致性断言。moven3 对四个相关用例复测 4/4 通过，包括同名、同区、失败、两次连续移动以及 CLI 与客户端处理入口。覆盖 stale version、重新读盘、重复、目标占用、回收与忙碌重试。分批通过，未重复整套 CI。movenlint 文档 7/7、Clippy 全目标 -D warnings 通过，最后单 Tab 测试辅助调整用 nextest 复验。日志 .local/herdr1229-moven*.log。git diff --check 通过。
- 已核对本次七个 hako 快照均已清理。未操作个人配置、安装、真实会话。未强杀进程、未做真实多机桌面验收。Tab 成功响应与笔记异步落盘有间隔，不能保证间隔内突然断电仍自动随行。未同步草稿不会自动迁往目标。回收时间仍为发现时间。

## FIFO 追加验收（取代上文统一队列未实施的结论）

用户随后明确授权。每个服务实例使用一个按需启动的 FIFO 工作线程处理笔记存储和成功移动后的独立归属迁移。普通请求含运行中最多 32 个，超额返回忙碌，迁移不受该额度限制。正常关停排空，队列有工作时预检、直接交接及延迟 Prepare 在断开前拒绝，Inspect 与 Cancel 原有检查不变。

- lab-aio（hack4fun）隔离 Linux x86_64，hako 默认测试并发。日志 .local/herdr1229-fifo{1,2,3}.log。首批 23 项通过。随后 nextest 覆盖服务端、交接、关停、笔记和移动，497 项通过 496 项。唯一失败是测试使用带终端宿主的客户端却期待 Inspect/Cancel 无条件通过。改用不带终端宿主的直接客户端，保留成功类型、Prepare 拒绝及连接状态断言。复测 notes_queue 和 notes_busy 共 5/5，含新增损坏文件用例。UI 热路径架构 6/6、cargo clippy --all-targets --locked -- -D warnings 和 git diff --check 通过。分批验证，未重跑完整套件。
- 覆盖不等待回执的写入→移动→读取、同版本双写、饱和时接收迁移、损坏存储字节不变及队列后续处理有效存储、正常销毁服务实例后新实例读回正文与版本。三个 /tmp 快照均已清理，HOME 下 herdr-build.* 为零。
- 迁移没有独立硬上限。磁盘长期阻塞会推迟正常退出。未测试真实断电或真实服务重启。Tab 成功响应和笔记文件落盘之间仍存在崩溃窗口。未改动个人数据、安装或运行服务。

## 12 月 29 日预览反馈

用户已认可 G/W/T 逻辑，保持原有归属。hdrfix29-panel、base、receipt、fileintent 覆盖横竖分隔、宽度拖动、紧凑操作、保存基线和文件意图。MA 检查异步回执与编辑期间再修改、旧帧鼠标命中、终端首行和小窗口。hack4fun 隔离 nextest 联合批次 261/261，Clippy 全目标通过，详见 .local/hdrfix29-preview.log。最终调整将旧帧命中裁切合入已有循环，后续检查见 .local/hdrfix29-ready.log。未操作真实笔记。

## 2026-12-29 Panel 两行工具栏与细线

用户确认继续原单。catrice panel29ui 使用保存的 Codex gpt-6-luna max。line 负责分隔线，bar 负责首行、标题与操作菜单，editor 负责嵌入态和 Editing → Live Preview，flows 做鼠标与撤销回归，docs 和 polish 更新三语草稿及清理，audit 只读复核。MA 确认关闭拖出取消，恢复原选区追加后打开目标笔记和导入流程。既有归属、持久化和独立阅读器保留。

hack4fun 隔离 Linux x86_64，9g 默认并发。见 .local/panel29ui-*.log。first、second、lint 中标题方法可见性、颜色类型、行号栏断言和旧方法告警已处理。final 的 just lint、95/95 定向 nextest、构建通过。固定窗口 Ctrl-hover 激活时 1/15 窗格中位数 1178/1209 微秒（+2.6%，非 Panel 专项）。恢复追加路径后 ready 的 just lint、UI 热路径 6/6、相关 46/46、调试构建通过。文档 7/7。未跑全套。六个临时目录已清理。

最终 hako 同步 src 文件 SHA256 清单摘要 05ef3e0a68d82ae0f8e1608ea6c9c5fbe06ef27c33f1d1facd317aa338ffbc53，两端一致。预览 SHA256 c76e4d5c69ccffe8fcb0282212e7167d79aac203ba8be9e930b9e9877b1c0559，本机软链接已切换。仅原生 status 和样例只读核对，未替换安装或操作服务。真实桌面视觉和手感待用户验收。

## 2026-12-29 Panel 截图反馈

用户确认五项修正。catrice panel30 作业沿用 Codex gpt-6-luna max，md 负责 Markdown 列表退出及嵌套，body 负责笔记行号与高亮，tabs 负责标签宽度与主题色，dock 负责分隔线，menu 负责作用域与正文右键菜单，flows 做原生输入路由测试，docs 同步三语说明，audit 复核旧菜单命中、复选框中间回车。行号状态按各笔记编辑器保存在内存，导入导出限已有文件流程。MA 复核修正并独立执行远端验证。

hack4fun 隔离 Linux x86_64，9g 默认测试并发。见 .local/panel30-*.log。initial 和 scope 的编译错误已解决，joined 177/182 后修复缩进切片越界、分隔线参考色和未收到释放时的下次点击，修正两个测试的坐标及按键序列。check 联合 184/184，just lint、UI 热路径 6/6、debug build 通过。文档 7/7。固定窗口 Ctrl-hover 激活 1/15 窗格中位数 1154/1188 微秒（+2.9%，非 Panel 专项）。未跑全套。5 个快照清理已核对。

两端同步 src 清单摘要 c166355122252fc96fb9c674525f202af9b726626e45ff24cf0d64fc9cee1a0f，预览 SHA256 7e8a482c8ec53d3e380ff5ebc378336c46a49b84afabf7db794c614b565b163c。只切换 .local/preview/herdr。原生 status 和样例已核对，真实桌面视觉、系统剪贴板及手感待用户验收。未替换安装、重启或交接服务。

## 2026-12-29 Panel 分屏与右键交互

用户确认推进。catrice panel31-split 负责拖放、几何和关闭，panel31-menu 负责复用 Pane 菜单及操作路由，panel31-editor 负责焦点、工具栏与滚动轨道，panel31-docs 负责三语 quick-start，panel31-audit 复核显式文件关闭及晚到回执的索引重映射。后者中断后核对进程和改动并接续。各作业末轮 Codex gpt-6-luna max。MA 审查和独立远端验收。

hack4fun Linux x86_64 9g 默认并发。详见 .local/panel31-*.log。first、routes、check 中间编译失败涉及导入和测试接口，joined 208/214、flows 221/222 后修复 Esc 路由并调整焦点、溢出菜单、文件标签测试及 Clippy。verify 联合 224/224，格式、全目标 Clippy -D warnings、UI 热路径 6/6、文档 7/7、Linux debug 构建通过。Ctrl-hover 激活 1/15 窗格中位数 1194/1201 微秒（非 Panel 专项）。未跑全套，真实鼠标与桌面视觉待人工验收。

本地与远端 src 清单 SHA256 95f96e18ffe1c5ed0a2de95b6a985624826a850b57b92f563cbe56104540501d，预览 SHA256 a87266057e92d641596aafb91028e9cd83c85969bb4591c719ea34fb96988b5a。六个临时快照均已清理。只切换 .local/preview/herdr，已核对两端原生 status 和样例目录，未更新安装或重启服务。

## 2026-12-29 Panel 关闭按钮、归属标题及原生菜单

用户确认后复用原单。catrice panel32-close 修复笔记鼠标关闭与 Esc 的路由区分，panel32-title 负责分屏归属、主题色及焦点，panel32-menu 负责共用菜单高亮与列对齐。均为 Codex gpt-6-luna max。MA 合并独立副本、审查后在 hack4fun Linux x86_64 9g 默认并发独立验证。

.local/panel32-joined.log 记录 230/230 定向回归、格式、Clippy 全目标 -D warnings、UI 热路径 6/6 和 debug 构建通过。测试从绘制坐标发送 Down/Up，关闭右侧 Global 和上侧 Workspace，核对剩余视图、草稿和终端输入隔离。菜单覆盖主题选中行和列位置。Ctrl-hover 激活 1/15 窗格中位数 1209/1185 微秒，非 Panel 专项。未跑全套或人工桌面验收。

两端 src 清单 SHA256 9bb588092588890eb8004c814e631374eefb77e536936c7ca0098ae7b1f1daae。校验 SHA256 1814017020548af9bd5684e6a1616577d84ed3496814ddcc7d4eddd5d75581fc 后仅切换 .local/preview/herdr，已核对远端快照清理、两端样例和原生 status。未替换安装或重启服务。

## 2026-12-30 Panel 独立标签组和总关闭按钮悬停

用户确认后沿用原单。catrice panel33-groups 负责分组、拖动、关闭、文件稳定 ID 及悬停，panel33-flows 负责真实输入事件回归，panel33-docs 负责三语 quick-start。文档作业首轮越界改了 view.rs 和 split.rs，MA 中断、核对文件事件和时戳，保留 .local/panel33-docs-draft 副本，仅撤销该作业的源码写入，接续后只更新文档。三个末轮均为 Codex gpt-6-luna max。两组上限，跨组只移动选中标签，源组空时收起；关闭组并入存活组且保留该组选择。

MA 审查和独立验证，hack4fun Linux x86_64 9g 默认并发，见 .local/panel33-*.log。first 中间编译失败，joined 234/238 和 lint 失败，check 237/238 和测试导入警告。修复文件 ID 方法可见性、边缘换轴、原组回退加载、窄屏文件名空间及测试定位。verify 定向 238/238，格式、全目标 Clippy -D warnings、UI 热路径 6/6、Linux debug 构建通过，joined 文档 7/7。Ctrl-hover 激活 1/15 窗格中位数 1167/1171 微秒，非 Panel 专项。未跑全套，真实桌面手感待验收。

两端 src 清单摘要 c366a5f8ecbffc08870811b28f760e98e60315ef59bdbbd986d4b4392a0664cf，预览 SHA256 8fb1d3e23887174c6c0a2cfc32925a6a341a07b28623a7a8d61a36b914affcc1。已核对远端本轮五个快照清理、原生 status 和样例目录，仅切换本机预览链接。未替换安装、重启或交接服务。

## 2026-12-30 嵌套分屏、按钮悬停与窄屏标题

用户确认解除双组上限。catrice panel34-layout 负责分屏树、输入和悬停，panel34-editor 负责嵌入式窄屏工具栏，panel34-flows 覆盖输入事件，panel34-docs 同步三语说明。均为 Codex gpt-6.3-astra low。MA 复核并在 hack4fun 隔离 Linux x86_64、9g、默认并发独立验证。

.local/panel34-first.log 239/240，20 列单组 Global 的 Save/Find 过早收纳，修复并保留原断言。文档 7/7。复核纠正拆分边缘范围过小。panel34-verify.log 定向 241/241 通过，包含 G/T 上下排列时仅将 W 拖至右侧、保留比例及草稿、关闭恢复、按钮悬停及窄屏布局。格式、全目标 Clippy -D warnings、UI 热路径 6/6、Linux debug 构建通过。Ctrl-hover 激活 1/15 窗格中位数 1158/1192 微秒，非 Panel 专项。未跑全套，桌面手感待验收。

两端 src 摘要 e4675ba7acc5d466a735f50c0f00a5afe473b6e8bca27d932fe205be09afc3e7，预览 SHA256 d99af78d089361f807bb49d1ac7cf27ebfd4b3391b5cf1b10050103d291ef34b。已核对两次构建临时快照清理、两端样例及原生 status。仅切换本机预览链接，未更新安装、重启或交接服务。

## 2026-12-30 统一 Panel 标签栏

按用户红框移除标签栏 Zoom、⋯、总 × 及对应命中区。保留分组编辑器关闭和窄屏工具，组栏空白、标签、正文右键提供 Zoom、适用操作、未显示标签和 Hide panel。catrice panel35-layout 负责绘制和输入，panel35-flows 负责鼠标回归，panel35-docs 同步三语说明。实际 Codex gpt-6.3-astra low。MA 审查和独立远端验收。

hack4fun 9g 默认并发，.local/panel35-first.log 定向 239/240，勾选列测试错按前缀查找。仅修正该断言和文档措辞后 panel35-verify.log 复验 1/1，两轮构建 SHA256 均为 61bb0de8fe30b06645bd124a04c0b19341b4e3ca4d40dea2fb0aadabbd36ece3。格式、Clippy 全目标、UI 热路径 6/6、文档 7/7、Linux debug build 通过。Ctrl-hover 激活 1/15 窗格 1200/1204 微秒，非 Panel 专项。最终 src 摘要 99c9b3957a52fcd6d2c5b8b96e562c2e04f3646c87e00797268251df30bfd45f。两快照均清理，核对两端原生 status 及样例，仅更新预览链接，未重启或替换安装。未跑全套或人工桌面验收。

### panel36 单组隐藏和标签排序
catrice close/order/flows 均由 MA 审核。单组标题 × 复用 Hide panel，分组关闭和独立阅读器保持原义。加入和合并时仅笔记槽按 G/W/T 排序。远端 hack4fun .local/panel36-first.log 247/247，UI 架构 6，通过 lint 与 Linux 构建，Ctrl-hover 1/15 panes active 1180/1211 µs。快照后补一条重开焦点断言，panel36-final.log 格式化源码 0d4a043d1b65115e401163fe1a13b1e483fa3404c19b98598ac40ac907c56ed3，notes_panel 31/31、文档7和 lint 通过。合并到后续桌面预览，待用户交互验收。

### ports38 · 嵌入底栏悬停
Edit / Editing ▾ 及实时 Markdown 语言控件激活时允许悬停覆盖。移出恢复，保留独立阅读器行为。lab-aio tests2 174/174 含三项 hover_tests，suite2 5186/5186。见[预览及验收](../12-30-ports-manager/verification.md)，待人工体验。
