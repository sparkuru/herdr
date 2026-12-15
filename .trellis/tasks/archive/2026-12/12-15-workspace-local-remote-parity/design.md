# 共用 Workspace 入口、视图和输入

## 现状与目标

[工具栏验收](../12-14-workspace-files-git-toolbar/prd.md)及 examples/plugins/files/{files,browser,search,search_worker}.py 是视觉和输入对照。src/client/endpoint/terminal_host.rs 现按 allowed 在插件宿主和 FileConnection 间二选一。直接 SSH 也占 Local 注册槽，必须以实际启动模式判定文件归属。

首连无 SEARCH 的代码路径见 src/client/file_connection.rs 与 remote_browser.rs。隐藏时 reconcile 取消请求，next_query 和 receive 均要求可见，tools 又决定入口。reset 在收到首个 Context 时还会清空搜索和模式。录屏不能证明首次打开行为，实施前须用空偏好复现。

## 连接和请求

- 连接身份按端点、generation、boot 组成。每个新身份只确认一次搜索能力。优先使用实际协商的能力与运行中服务的工具事实。仅有旧版 files.search.v1 时，通过已有 Context + Tools 异步确认。Tools 中 git 表示当前仓库，search 表示 rg 探测成功。不能把方法存在当成工具存在。
- 入口探测与可见面板的单请求队列共用传输，避免后发请求使服务端取消前一项。隐藏时允许完成一次探测，无 List、Git 状态、Read、Search 或周期 Context。探测失败保持终端可用，显式刷新或新连接可重试。当前目录无效时按目录变更重新确认。首次选择 SEARCH 后获取根目录不能重置用户已输入的查询。
- 目录与能力分开失效。换目录或 Space 时废弃列表、Git、预览、匹配和旧 token，关闭面板取消扫描与防抖，断线再清除能力。应答匹配连接身份、请求号、浏览修订及原查询选项。沿用 150 ms 防抖及超时取消。按 [remote-paths](../12-15-remote-paths/prd.md) 的选择契约传递原始路径、根标识与原目标，显示字符串不得回流为文件参数。不要把浏览目录来源当成路径插入目标。

## 视图和输入

复用 RemoteBrowser、shell/dock、中央 reader 与调色板。仅在输入或状态变化后更新布局与滚动，渲染和命中测试共用矩形。保留 HERDR、WORKSPACE、SEARCH、底部菜单和焦点转移。工具栏按宽度 ≥16、10–15、4–9 分别使用完整标签、带括号短标签、单字母。只有选中文字填色。空白无动作，重复点击当前项幂等。◇/◆ 固定当前根，↻ 刷新两视图，取消 g/p/u/r 与底栏重复提示，保留 c、P、方向键、j/k、Enter、空格和 q。P 和点击未固定目录名只在允许选择目录的后端打开输入框，Esc 先退出提示。不得让远端 v1 接收客户端任意根路径。

本地沿用当前 Tab 未缩放第一 Pane 和持久 Space key，保留跨 Tab、恢复和不同会话隔离。旧 SSH 保留服务端焦点目录、连接级 Space pin 与根令牌边界。新端扩展目录来源时须另行协商并由服务端校验。维护树展开状态、分页、XY 标记、暂存和未暂存分组，同一项可出现两次。SSH Git 沿用目录内范围。非仓库及缺 Git 只影响 Git。保留本地受限 PNG/JPEG 和文本预览，只有确认本机来源才能进入本地 reader。远端只展示端点返回的文本，结果行超出 64 KiB 或 4096 行时提示截断，不能显示错误行。

## 搜索兼容性

保留 files.search.v1 的忽略大小写字面语义和现有四项能力的独立识别。建议独立协商 files.search.options.v1，使用新的 JSON 查询变体携带大小写、全词、正则，严禁未协商时向旧查询添加可能被忽略的字段。服务端只用参数数组调用 rg，保留隐藏文件、排除 .git、忽略规则、8 MiB、4 秒、200 匹配及输出上限。需要突出匹配时由新响应携带首个匹配范围，按 UTF-8 边界检查并在清洗控制字符后调整。旧端按可证实能力显示。无 rg 的路径交给 [fallback](../12-15-workspace-capability-fallback/design.md)。

对齐带光标的查询框、Aa/ab/.*、Ctrl+T/W/R、Ctrl+A、Ctrl+C/Esc、Enter、分组计数、折叠、行号和结果定位。点击匹配行预览并滚动到匹配处。保留活动面板的输入优先级，查询不得泄漏到底层终端。无匹配、非法正则、超时和截断分开反馈。

## 切换与回退

先对齐 SSH 视图和入口，再接入本地原生默认值。无插件也能使用基本功能。保留用户显式选用插件的方式、旧端插件宿主和第三方入口，不重写安装、配置或现有 pin。一个面板只由一个提供者处理，切换前按原有顺序退役旧实例，兼容迟到的 Open 和 ACK。旧 SSH 缺 Files 时保留被动概览。未完成下面验收前保留旧本地选择路径，按提供者回退，不移除已发布能力。
