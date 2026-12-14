# 右侧插件与图片覆盖层：现状证据

本文件记录规划阶段的静态代码阅读，不代表已选定最终实现，也不代表执行过图形或端到端测试。

## 右侧宿主和插件

- 客户端布局目前由左侧栏、标签栏和主终端区域组成，没有独立右侧区域：src/client/shell/state.rs:72，src/client/shell/config.rs:426。
- 现有插件基于可执行命令、动作、事件和终端 pane；v1 不提供原生非终端插件界面：docs/next/website/src/content/docs/plugins.mdx:6。
- 插件 pane placement 仅有 overlay、popup、split、tab 和 zoomed；split 属于目标 pane 所在 Tab，默认分割比例为 0.5：src/api/schema/plugins.rs:463，src/app/api/plugins/panes.rs:82。
- 服务端当前推送的 PaneSurfaceFrame 是活动 Tab 的终端画面：src/protocol/wire.rs:1266。独立于 Tab 的插件画面需要另行设计数据来源、生命周期和组合方式，不应假设现有 surface 能直接满足该语义。
- 插件命令接收启动时的上下文；startup hook 是一次性命令而非受监管的常驻进程：docs/next/website/src/content/docs/plugins.mdx:247，src/app/api/plugins/panes.rs:248。持续运行的右栏如何感知客户端、Space 和焦点变化尚需设计。
- 现有 endpoint 握手支持声明方法和能力：src/protocol/endpoint.rs:93。保留已发布 codec 与方法的兼容约束见 AGENTS.md 和共享架构规范。
- 每个客户端的 Shell 投影已有自己的活动 Space / Tab 和各 Pane 的 cwd：src/server/client_shell.rs:37，src/server/client_shell.rs:124。应优先复用该权威状态和布局信息，向插件桥接最少必要上下文，而不是重复实现一套会话跟踪。
- 插件可以通过本地 socket 订阅 Space、Tab、Pane 和 layout.updated 等事件：src/api/schema/events.rs:18。事件历史有限，断流或事件丢失后需依据现有约定重新订阅并用权威快照对账；pane.focused 可来自任意客户端且事件中不标识客户端，因此不能把它直接当作某个客户端的当前视图：docs/next/website/src/content/docs/socket-api.mdx:789。
- 阶段 1 的候选方向是客户端负责右栏大小、显示和输入，运行时负责独立于 Tab 的插件进程资源；可复用插件注册和终端运行时，但现有 plugin_panes 记录要求真实布局 Pane，不能把独立右栏伪装为普通 Pane：src/app/api/plugins/panes.rs:82，src/app/state.rs:1412。

## 文件和 Git 状态

- 插件上下文含 workspace_cwd 和 focused_pane_cwd，但两者可能来自当前 pane；点击插件后如何避免将插件自身当作项目终端需要设计：src/app/api/plugins/context.rs:347，src/app/api/plugins/panes.rs:341。
- Space 包含有序 Tab；现有 Space 标识目录取第一个 Tab 的 root_pane，但 Pane 交换只交换布局树中的叶节点，root_pane 身份不会自动随视觉位置交换。因此“首个 Pane”不能未经理解就等同于现有 root_pane：src/workspace.rs:1011，src/workspace/tab.rs:38，src/layout.rs:279。
- 用户选择的是当前 Tab 按布局排列的首个 Pane，而不是 Space 首个 Tab 的 root_pane。Pane 目录现有路径优先读取运行时 cwd，回退到终端状态中的 cwd：src/workspace/tab.rs:532。
- Tab 缩放时可见 surface 可能只包含被缩放 Pane；首个 Pane 应来自权威布局树而非当前可见 surface。现有 layout.export 可提供完整布局及尽力获取的 cwd，但尚未开放为 client-shell 端点通道方法：src/ui/panes.rs:386，src/app/api/layouts.rs:283，src/api/schema.rs:97。
- Pane 交换会发出 layout.updated，事件订阅支持该事件，但插件清单的 event hook 名单不包含它；首个 Pane 规则如按布局变化，不能仅假定现有 hook 足以感知全部位置变化：src/app/api/panes.rs:928，src/api/schema/events.rs:83，src/api/schema/events.rs:286。
- TerminalCwdReported 更新 Herdr 终端 cwd 并触发状态投影刷新，但该路径本身不产生 pane.updated；不应假设单靠插件事件钩子能覆盖所有 cd。Pane runtime 也支持读取进程 cwd；具体变化可见性依 shell 集成和平台而定：src/pane.rs:2268，src/app/actions.rs:1645，src/app/api.rs:380。
- Space ID 会在支持的快照中保存并恢复，但生成器是进程内计数器，插件状态目录属于用户级插件而非天然按 Herdr 会话隔离；持久化各 Space 的 pin 时需要处理多会话身份命名空间、旧快照与恢复失败，不能仅以可能重复的 w1 等短 ID 存储：src/workspace.rs:107，src/persist/snapshot.rs:52，src/persist/restore.rs:327，docs/next/website/src/content/docs/plugins.mdx:204。
- 当前 Git 状态刷新需求主要提供分支与 ahead/behind 信息，不是文件树所需的逐文件工作区状态：src/workspace/git/status.rs:16。
- Git 状态必须按插件选中的实际目录计算；pin 或当前 Tab 的首个 Pane 可能位于与 Herdr Space 标识缓存不同的仓库。现有状态刷新以首个 Tab 的身份 Pane 为基础，不能直接替代文件树逐文件状态：src/app/git_refresh.rs:196，src/workspace.rs:1011。
- [VS Code 官方说明](https://code.visualstudio.com/docs/sourcecontrol/quickstart#_step-2-make-changes-and-review)展示 Changes / Staged Changes 及未跟踪、已修改的文件状态；本任务借鉴其状态呈现，不自动包含暂存、提交等写操作。用户提供的截图有点文件及被忽略目录，不能把 VS Code 自身的默认隐藏规则直接当成本项目需求。
- 用户另提供文件树标题栏截图，箭头指向圆形刷新图标；该位置作为手动刷新入口参考，文件树与 Git 状态仍需在右栏可见时自动刷新。
- 本轮范围是本地工作区；SSH 连接不应因该功能受损，且远程路径不能在本地错误解析。远程实现机制留待后续。

## 图片覆盖层

- 现有 popup 在中间 pane surface 中定位，且不替换底层 pane：src/client/shell/composition.rs:585。
- popup 是服务端会话级单例，路由所有键盘输入，并在 popup 存在时拦截其外部鼠标输入：src/app/state.rs:985，src/client/shell/input.rs:636，src/client/shell/mouse.rs:930。
- popup 内 Kitty 图像会被纳入图形场景；现有测试验证弹窗图片和背景图片的遮挡：src/kitty_graphics/surface.rs:650，src/client/shell/tests/graphics.rs:498。
- 因此，现有机制是图形和居中的可复用基础；用户要求打开预览时仍能操作右侧文件树，现有会话级模态 popup 不能直接满足该交互。
- 用户已确认右栏在预览期间仍可操作、切回终端时关闭预览。需保持原 popup 合同，考虑独立客户端展示状态与焦点路由；现有图形 scene 是整体替换，图片 wire source 与 format 是冻结类型，不能简单追加枚举或覆盖现有终端图层：src/kitty_graphics/surface.rs:348，src/protocol/wire.rs:1148。
- 本地预览图片仍需独立的客户端图像资产和命名空间；现有 RGB、RGBA、PNG 的 Kitty 格式不等于已有 JPEG/WebP 文件解码能力，格式范围和解码方式要与首版验收一起确定：src/protocol/wire.rs:1166，Cargo.toml:29。
- Cargo.toml 当前显式包含 png 依赖；所需图片格式、解码、尺寸限制和外层终端降级仍需针对最终需求研究，不能据此宣称任意图片格式或终端可用：Cargo.toml:29。

## 文本和代码预览

- 用户希望以阅读为主，同时支持文本和代码；高亮按需加入，不是独立的编辑器或必须先完成的子系统。
- 现有 release notes 使用 Ratatui 文本和滚动度量，可借鉴布局，但会去除代码围栏、去掉行尾空格并转换部分标题，因此不能直接用作保留原文的通用文件阅读器：src/ui/release_notes.rs:66，src/ui/release_notes.rs:196。
- 现有 Unicode 显示宽度辅助可供使用，长行、缩进、非 ASCII 宽度、二进制检测和大文件策略仍需以文件阅读场景验证：src/ui/text.rs:3。

## 尚未选择的实现路径

- 可考虑在客户端宿主独立插件进程、在服务端托管独立终端 surface，或由宿主绘制插件提供的声明式内容；各方案的客户端状态、插件生命周期与现有协议影响不同。
- 是否扩展现有 popup、增加客户端本地覆盖层，或选择其他预览路径，应由交互需求和兼容约束决定，不能仅凭接口名称推断可复用。
