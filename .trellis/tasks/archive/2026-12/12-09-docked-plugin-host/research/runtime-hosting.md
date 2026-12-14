# Research: 独立插件终端的归属与生命周期

- Query: 如何为每个客户端提供独立插件终端，复用当前插件注册和终端运行时，并让持续变化的 Space / Tab / 布局上下文正确到达插件？
- Scope: internal，静态代码与项目合同检查
- Date: 2026-12-11

## Findings

### 现有能力与不能直接复用的部分

- 插件通过 `herdr-plugin.toml` 声明命令，已有 link/install、全局启用状态、平台检查、根目录和用户状态目录。`load_plugin_manifest` 解析并校验（`src/app/api/plugins/manifest.rs:118`），`handle_plugin_link` 注册（`src/app/api/plugins/mod.rs:68`），普通 pane 启动前检查清单可用、enabled、平台及入口，再将程序路径相对于插件根目录解析（`src/app/api/plugins/mod.rs:436`、`:479`）。版本检查比较基础版本（`src/app/api/plugins/manifest.rs:227`、`src/update.rs:87`）。fork 与上游可以共用基础版本，因此 `min_herdr_version` 单独不能证明 fork 特有宿主可用，仍需明确的能力和合同版本协商。
- 当前入口只含 actions、startup、events、panes、link_handlers（`src/app/api/plugins/manifest.rs:11`）；`PluginPanePlacement` 只有 overlay、popup、split、tab、zoomed（`src/api/schema/plugins.rs:463`）。split 实际插入目标 Tab（`src/app/api/plugins/panes.rs:82`），`plugin_panes` 对象必须指向有效布局 Pane（`src/app/state.rs:1412`），因此不能把独立右栏伪装成普通 pane；也不应不加兼容分析就给旧 JSON placement 增加未知枚举值。
- `popup` 是一个 session-modal 单例，并使用全局活动 workspace；打开时要求当前 workspace、tab、focused pane，且已有 popup 就报错（`src/app/popup.rs:99`、`:116`；`src/app/state.rs:985`）。它可作为“非布局终端”的启动和回收**参考**，不是多客户端右栏的容器。
- `TerminalRuntime::spawn_argv_command`、`resize`、`try_send_bytes`、`try_send_paste` 和 `render` 分别提供可复用的 PTY、尺寸、输入及终端渲染原语（`src/terminal/runtime.rs:194`、`:280`、`:446`、`:501`）。popup 展示了分配内部 `PaneId`、`TerminalId`、`PaneLaunchEnv::without_pane_identity()`、禁用 agent detection、构造 `TerminalState` 和登记 runtime 的例子（`src/app/popup.rs:67`、`:137`）。这些原语**不是完整的独立实例生命周期**。
- 普通 plugin pane 的启动环境包含插件路径、API socket、插件 ID、入口和序列化的初始 `HERDR_PLUGIN_CONTEXT_JSON`（`src/app/api/plugins/panes.rs:248`），但环境变量不会随焦点变化更新。插件 startup hook 是一次性命令而不是受监管的常驻服务（`src/app/api/plugins/runtime.rs:161`；`docs/next/website/src/content/docs/plugins.mdx:247`），不能用它替代右栏实例的持续更新通道。
- 新的声明入口须同时被 manifest 解析及校验、插件列表/离线注册和安装预览使用；预览目前会列出所有可执行 pane 命令（`src/cli/plugin.rs:954`、`:1007`），安装在 build 后重新读取并比较 manifest（`src/cli/plugin.rs:319`）。新入口也须纳入这两处，避免用户预览时看不到随后启动的命令，或 build 前后替换入口而不被比较发现。

### 客户端托管与服务端托管的取舍

| 方案 | 可复用与边界 | 主要失败模式 |
| --- | --- | --- |
| **客户端直接创建本地 PTY** | 客户端本就拥有几何、焦点、命中和最终合成（`src/client/shell/state.rs:71`），可以独立显示。 | 客户端需新增插件注册/平台校验、用户目录与受监管 PTY 生命周期；现有共享终端 API 和 server 运行时看不到其进程，不符合本任务已选的服务端运行时及公开中性接口方向。切到 SSH 时尤其容易把远端路径误当作本地文件，断线/退出及多客户端清理也需要重做。不能声称现有客户端已有这套宿主。 |
| **服务端管理每客户端独立终端，客户端管布局与合成** | 复用插件注册、argv/env、TerminalRuntime 和 server 的连接身份；不修改工作区 Tab 布局。服务端持有进程与终端的运行事实，客户端持有可见性、宽度、焦点和右栏命中。符合 `AGENTS.md` 运行时/客户端边界与已选方案。 | 当前 runtime、render 和退出处理仍以 pane 为中心，需补充独立实例路由；伴随新增能力协商、画面/输入合同和有界上下文通道。重连/交接、退出、隐藏和过期消息如果不处理会泄漏进程、串客户端或引发多余渲染。 |

建议采用第二种。`TerminalAttach`/`TerminalObserve` 虽可向单终端提供直接流，但连接会进入专用模式，attach 有独占 owner 与 resize lock（`src/server/headless.rs:1304`、`:1737`）；它不是“在同一 shell 客户端同时合成当前 Tab 和第二终端”的现成 API。可以借鉴其终端流实现，不能假设直接附加即满足任务。

### 建议的实例和上下文合同

1. 服务端为每个启用实例建立独立资源记录，至少关联客户端连接身份、服务端 boot/连接代次、插件/入口、内部 pane 与 terminal 身份和可见状态。对外使用中性的实例/资源身份；内部 `PaneId` 只作为现有 PTY 管线的实现细节，不注册到 Tab 的 `plugin_panes`、不冒充普通 pane。控制方法和功能发现放在可公开的中性 runtime/API 路径，并通过可选端点能力传递至 TUI；不改变 Generation 1 冻结字段/枚举。
2. 启动前检查能力、真实本地端点、安装和平台；取得插件有效安装代次并复用现有 argv 路径、受保护 env、用户目录和 PTY 解析。创建任何一步失败都撤销已建的进程、记录与通信端点；安装后的更新/卸载需尊重正在运行实例所需的原文件（`docs/next/website/src/content/docs/plugins.mdx:192`），新入口须检查当前安装租约如何覆盖其生命周期。
3. 首次向实例发送完整且版本化的所属客户端上下文；提供与 PTY 键盘输入分离的有界控制通道，后续传递有序的完整上下文替换或等价修订版本。至少包括 endpoint、Space、Tab、权威未缩放布局的首个 Pane 及可用 cwd、可见状态和尺寸；标签按可用性提供。断流后读最新完整上下文，且实例代次不匹配的迟到消息应丢弃。具体 IPC 传输及控制方法仍需按当前 endpoint 协商机制细化，不能把键入的字节流当控制消息。
4. 当前每连接的 `ClientShellLocation` 记录 focused workspace 和各 workspace 的 active tab（`src/server/clients.rs:63`），shell 投影以该连接的位置决定对应 workspace/tab（`src/server/client_shell.rs:48`）。不应调用使用全局 `state.active` / `ws.active_tab_index()` 的 `current_plugin_context` 充当每客户端真相（`src/app/api/plugins/context.rs:32`、`:298`）。
5. 对该连接选中的 tab，从 `tab.layout.root()` 沿 `Node::Split.first` 直到 `Node::Pane` 得到首个布局 Pane（`src/layout.rs:72`、`:350`、`:557`），而非 `Tab.root_pane`、focused 或缩放后的可见 surface。`swap_panes` 只交换树叶身份（`src/layout.rs:279`）；cwd 按 `Tab::cwd_for_pane` 的 runtime 后备 terminal state 规则读取（`src/workspace/tab.rs:532`）。查询/变更驱动时执行，避免每个客户端每帧全树分配或频繁读取进程 cwd。
6. 现有 `layout.export` 能导出完整原始树与 Pane cwd（`src/app/api/layouts.rs:283`），但并未作为 client-shell endpoint 请求方法开放（`src/api/schema.rs:99`）；现有 `pane.focused` 也可能来自任一客户端且事件没有客户端身份（`docs/next/website/src/content/docs/socket-api.mdx:824`）。全局事件只能用作失效提示；如采用订阅，需遵守 `events_lost` 后重新订阅和以权威快照对账（同文件 `:796`）。处理 `TerminalCwdReported` 时要意识到它更新终端状态但本身不发普通 pane.updated（`src/app/actions.rs:1662`）。

### 退出、隐藏、渲染与交接

- `PaneRuntime` 在子进程结束时按内部 `PaneId` 发送 `AppEvent::PaneDied`（`src/pane.rs:2822`）；现有路径仅对单个 popup 特判，再按 workspace pane 查找，否则告警并返回（`src/app/api.rs:237`；`src/app/actions.rs:2100`）。新的实例必须先识别并幂等回收其 terminal state、registry runtime 和上下文通道；主动关闭后迟到的退出事件也不能当作工作区 Pane 处理。复用 `shutdown_terminal_runtime`（`src/app/runtime.rs:30`）并避免影响其他客户端。
- 客户端断开时现有 `remove_client` 首先释放该连接的 held input，并清理其附带资源（`src/server/headless.rs:946`）。独立实例也应在此连接所有权边界下释放键鼠状态、停止 PTY 并清理控制通道；跨连接请求必须验证实例 owner。插件退出或进程启动失败只在所属实例/客户端显示局部状态。
- 仅把 runtime 放进 registry 不够：即时 PTY 来源由可见 Tab Pane / popup 构成（`src/server/headless/render.rs:294`、`:315`），而未能映射 terminal 的来源又被保守当作可见（`:368`）。必须显式登记所属客户端**可见**的独立来源，并在隐藏时从呈现工作剔除；显示后按最新上下文和尺寸重新校准。隐藏仍允许 PTY 正常解析，但可向插件发送不可见通知，停止其不必要工作；不能指望任意插件会自动自行暂停。
- 现有单 Tab surface 绘制只遍历布局 pane、可选 popup 并管理一致的内容代次（`src/server/client_shell.rs:297`）；第二终端需要新的合成/传输路径，包含尺寸、内容代次、光标与按键鼠标能力，不能覆盖原 Tab 的 surface 或修改旧冻结 codec。不同实例的图形资源也不得与已有图片冲突。
- Unix live handoff 先断开所有客户端，`remove_client` 被调用（`src/server/headless.rs:1715`），只导出 tab pane 对应 runtime（`src/server/headless/lifecycle.rs:48`、`:80`），其余 runtime 在交接 drain 时不被保留（`:214`）。因此可明确选择**实例随客户端断开结束，重连后创建新实例并重新发完整上下文**，无需悄悄把实例当成可恢复 tab；实施须验证失败回滚时客户端也可重建，不能泄漏旧实例或影响原工作区 PTY。

### 改变共享状态前须保护的现有测试

- 插件启动和已有资源语义：`plugin_pane_open_uses_plugin_root_title_env_and_target_context`（`src/app/api/plugins/mod.rs:1915`）、`plugin_pane_open_popup_is_layout_neutral`（`:2372`）、`plugin_pane_record_survives_pane_move`（`:3751`）、`pane_exit_removes_plugin_pane_record`（`:3798`）。
- 多客户端和输入释放：`client_shell_tab_focus_changes_only_the_source_connection`（`src/server/headless/tests/mod.rs:1871`）、`client_shell_hidden_pane_rejects_presses_but_accepts_releases`（`:2935`）、`client_shell_release_cleanup_does_not_promote_and_survives_disconnect`（`:6460`）、`popup_owns_keys_text_paste_and_mouse_before_shell_controls`（`src/client/shell/tests/popup_focus_projection.rs:210`）。
- 布局与输出：`swap_panes_exchanges_leaf_ids_without_changing_cells`（`src/layout.rs:961`）、`layout_export_returns_portable_tree`（`src/app/api/layouts.rs:678`）、`hidden_pty_sources_coalesce_to_one_wake`（`src/render_signal.rs:144`）、`immediate_pty_source_wakes_pending_hidden_work`（`:156`）、`terminal_popup_is_visible_and_modal_only_on_its_owning_tab`（`src/server/headless/tests/mod.rs:3132`）。
- 端点兼容：`frozen_generation_one_handshake_decodes`、`frozen_generation_one_snapshot_decodes`（`src/protocol/endpoint.rs:281`、`:303`）、`client_shell_graphics_payload_codec_is_frozen`、`server_endpoint_control_tag_is_frozen`、`client_shell_server_message_tags_are_frozen`（`src/protocol/wire.rs:2635`、`:2696`、`:2720`）、`advertised_client_shell_method_shapes_stay_at_the_v1_contract`（`src/server/client_commands.rs:241`）。保持旧值及可达 enum append-closed，另加新功能的行为、双客户端隔离、失效和退出测试；旧测试绿灯并不能证明新合同。
- 此工作横跨运行时、协议、输入和客户端状态，属于项目定义的 refactor/release risk：移动核心代码前先明确受保护行为、按需增加特征测试并进行 roundtable（`AGENTS.md` 的 Testing 规则）。如果更改 pane-scaled 渲染或布局路径，先后在固定几何下比较 1 与至少 15 个 pane 的 `just bench-render-scale`。

## Files found

- `src/app/api/plugins/{manifest,panes,context,runtime}.rs`：插件清单、启动环境、静态上下文和启动钩子。
- `src/terminal/{runtime,runtime_registry}.rs`、`src/pane.rs`：独立 PTY 可复用原语及 PaneId 事件。
- `src/server/{clients,client_shell,headless}.rs`、`src/server/headless/{render,notifications,lifecycle}.rs`：连接投影、渲染过滤、退出和 handoff。
- `src/layout.rs`、`src/workspace/tab.rs`、`src/app/api/layouts.rs`：未缩放布局顺序、cwd 及布局导出。
- `src/cli/plugin.rs`、`docs/next/website/src/content/docs/{plugins,socket-api}.mdx`：安装预览、插件持久性及事件恢复合同。

## Related specs

- `AGENTS.md`：客户端/运行时边界、冻结端点、性能与风险验证。
- `.trellis/spec/trellis-plus/index.md`、`development-principles.md`、`development.md`、`architecture.md`；fork 基础版本限定见 `fork-release.md`。
- `.trellis/tasks/archive/2026-12/12-09-docked-plugin-host/{prd,design,implement}.md` 与父任务规划。

## Caveats / Not Found

- 此次仅静态调研，没有运行构建、测试、基准或真实终端交互；上列测试是待保护基线，不代表本次已通过。
- 实例生命周期与版本化上下文通道是研究推荐，不是现成可调用 API；具体可用的客户端识别、传输背压、协议命名和跨平台适配需要实施及协议评审确认。
- 默认开发验证仅 Linux x86_64；不能推断 Windows/macOS 或远端工作区已受支持。
