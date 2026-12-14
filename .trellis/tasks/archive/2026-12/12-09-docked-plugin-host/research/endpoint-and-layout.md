# Research: 独立右栏的布局、协议和输入边界

- Query: 如何在保持 Generation 1 客户端兼容和现有终端行为的前提下，为每个客户端呈现一个独立插件终端？
- Scope: internal，静态代码与项目规则审阅。
- Date: 2026-12-11

## Findings

### 当前布局与尺寸

- `ClientShellLayout` 目前只有左栏、标签栏、移动端标题与一个 `pane_surface`（`src/client/shell/state.rs:72`）。`ClientShellConfig::layout` 在移动宽度优先返回移动布局，在桌面从整屏减去左栏再划分标签栏和中央区域（`src/client/shell/config.rs:426`）。可在桌面布局中先预留独立右栏区域，再以剩余宽度计算中央 surface；需要为零宽、过窄和移动布局定义可用的几何，不让中央终端被挤掉。
- 初始握手尺寸来自配置和保存的偏好（`src/client/shell/config.rs:491`），之后的尺寸来自 `ClientShellState::surface_size`（`src/client/shell/state.rs:1239`）和 `client_shell_resize_message`（`src/client/shell_runtime.rs:86`）。右栏开关/拖动、启动、重连和窗口变化都必须从同一布局计算中央尺寸，另单独更新插件终端的尺寸。现有左栏拖动以 `invalidate_pane_surface` 加 `outcome.resize` 通知运行时（`src/client/shell/mouse.rs:8`；`src/client/shell_runtime.rs:758`）；可借鉴，但右栏自身也需尺寸和重绘通知。
- 中央尺寸的 PTY 控制权是每 Tab 有一个客户端的现行规则（`src/server/headless/client_views.rs:693`）；两个客户端查看同一 Tab 不能假定各自都能独立改变该 PTY 的真实尺寸。右栏独立实例的尺寸应由各实例所属客户端决定，不能篡改这个控制权规则。
- 客户端自身 `ClientChromePreferences` 已有有默认值的可选字段和原子替换保存（`src/client/shell/preferences.rs:17`、`:63`），适合作为右栏宽度与显隐偏好的参照，旧偏好文件必须仍可读取。若插件能力不可用，保留原有中央几何和连接，不反复发起启动请求。

### 独立 surface、版本与能力的候选合同

1. 为中性终端资源/插件生命周期增加可公开发现的版本化 API 操作，定义谁拥有实例及其清理规则；继续复用现有插件注册与实际终端运行时。业务行为不可只存在私有 TUI socket。已有用户可访问的 `herdr terminal session observe/control` 流可供研究运行时访问语义，但目前不能据此假定它已能打开或控制新的独立插件实例（`docs/next/website/src/content/docs/persistence-remote.mdx:145`；`src/client/terminal_sessions.rs:173`）。
2. 对 UI 所需的高频帧和语义输入，候选方案是在现有 `EndpointControl { kind, data }` 双向封套上定义单独命名、单独版本的 surface 与输入控制；例如独立的 `endpoint.terminal-surface.v1`，不是将字段或变体追加到冻结的 `PaneSurfaceFrame`、`ClientMessage`、`ServerMessage` 或其可达类型。现有 `endpoint.surface-delta.v1` 说明命名控制可以承载有大小检查的 base64 编码二进制载荷（`src/protocol/surface_delta.rs:178`）；最终载荷的类型、大小上限和版本必须在实现时固定并记录，不能简单依赖无界 JSON。
3. 新能力必须双向协商：服务端 welcome 广告新的可选 capability，客户端 hello 通过有 `serde(default)` 的可选标志表示接收新 surface；只在双方支持且入口方法可用时启动/发送。现有 hello 和 welcome 的可选字段、能力列表及最低 Generation 1 已在 `src/protocol/endpoint.rs:56`、`:103`、`:176`；已有客户端忽略未知可选控制（`src/client/endpoint/control.rs:20`），旧服务端也不会广告新能力。服务端不应让旧客户端承担无用的帧生产成本。
4. 新 surface 的完整初始帧至少应绑定 endpoint、连接 generation、服务端 boot、所属实例、上下文/geometry 代次及单调 surface 序号，携带有界的帧、光标、必要的鼠标能力和相关图形元数据。新实例、断线或基线丢失时先发送完整帧，再考虑按版本声明的增量；不能借用中央 `PaneSurfaceFrame` 的实例或 revision。增量只在匹配基线成功发送后提交，丢弃/覆盖重发时重新取得可恢复的完整帧。结构可复用既有帧中的不可变类型，但新协议一经发布亦应视为冻结。
5. 新 API 负责生命周期与共享事实，独立的高频 surface/输入控制需要有清楚的中性公开或可复用对应方式；现有 client-shell API 桥串行限制每连接一个未完成命令且非活动 surface 下拒绝大部分方法（`src/server/headless/endpoint_requests.rs:12`、`:58`、`:65`）。因此不要逐键或逐帧占用这个串行命令通道，也不要假定任意新增 API 自动带有正确客户端身份。

这些是可行方向，不是已实现或已验证的协议。具体 API 名称、客户端作用域、配额与帧编码仍需在实施中结合运行时研究定稿；必须审查中性公开 API 和连接所有权是否都能实际满足。

### 顺序、背压和失效

- `ClientWriterQueue` 只有一个 pending-state 槽和一个 render 槽，状态发送会替换旧状态，render 已满则返回 Full（`src/server/client_transport.rs:309`、`:411`、`:431`）。不能把插件帧直接当第二条无协调的中央 render 流，也不能把无界帧塞入可靠控制队列：应定义两条 surface 的有界公平调度、可恢复的覆盖/重试及各自的已发送基线，并让慢客户端或隐藏右栏只影响该客户端。一个可能实现是分别保留最新完整帧并在 writer 有空间时调度，仍须验证生命周期和基线提交。
- 快照与中央画面以 boot、projection revision 和连接 generation 对齐；`compose` 会等待一致投影（`src/client/shell/composition.rs:182`）。插件上下文与帧需要同等级的实例和代次核验，处理先后到达、断线、重连、切 Space/Tab、隐藏及退出，迟到帧不应重新打开旧插件或显示在新上下文。
- 特别注意 `shell_projection_revision` 目前只在既有快照、completion/question 或 agent-view 比较发生变化时增长（`src/server/headless/render.rs:635`）。原始布局叶顺序改变而旧快照不变时，不保证增长；应把新上下文差异纳入变更判定或维护其独立递增版本，确保 Pane 交换、移动与缩放后的首 Pane 更新可观察。
- `EndpointControl` 当前无论活动端点与否都通过接收过滤（`src/client/endpoint/message_policy.rs:20`），不要依赖该过滤隔离插件画面；需要显式验证发送端点、连接 generation、boot、实例和当前激活/可见状态。切换端点时应用现有 projection 清理与 presentation lease 思路（`src/client/shell/state.rs:1259`；`src/client/endpoint/message_policy.rs:3`）。
- 每次右栏显示/重新连接都应请求权威上下文与完整帧；隐藏应停止无谓的界面刷新与非必要后台工作，断线/禁用/退出时释放相应实例与输入，不能清理其他客户端资源。客户端断开最终经过 `remove_client_and_resize_if_needed`（`src/server/headless.rs:1028`、`:2658`），该边界需纳入实例清理。

### 输入、合成和旧 popup

- 当前键盘目标只有 Pane 与 Popup（`src/client/shell/state.rs:770`），`route_key_press` 在普通终端模式默认路由到焦点 Pane，并优先处理现有 modal/popup（`src/client/shell/input.rs:612`）。应加入独立实例目标及客户端局部焦点，同时保留快捷键、前缀、粘贴、IME 和旧 popup 抢占行为。
- 客户端按按键租约把 release 送回原始目标，焦点丢失时主动释放（`src/client/shell/input.rs:393`、`:452`）；鼠标拖动保存原命中位置，跨区 release 仍回原终端（`src/client/shell/mouse.rs:890`）。服务端也跟踪 Pane/Popup 的 held input，并在断开时释放（`src/server/clients.rs:28`；`src/server/headless.rs:994`）。两侧都必须扩展插件实例的租约，确保 focus、隐藏、实例替换、拖动跨区和断线不会让键或按钮卡住，也不能把 release 发给新实例。
- 中央渲染要求 snapshot 与 surface 对齐，先绘制 chrome，再将中央帧 blit 到中央矩形、计算每 Pane 和分割线的命中（`src/client/shell/composition.rs:182`、`:262`、`:370`）。右栏帧应单独裁切到右栏并生成独立命中；插件帧异常不能导致中央帧无法组合。现有 popup 在中央 surface 内绘制且键鼠模态（`src/client/shell/composition.rs:585`；`src/client/shell/input.rs:636`；`src/client/shell/mouse.rs:930`），应保持其优先级和交互不变。
- 主 surface 安装会以 `set_scene` 整体替换图形 scene（`src/client/shell/state.rs:1825`；`src/kitty_graphics/surface.rs:348`），编码时只传中央和 popup 原点（`src/client/shell/graphics.rs:59`）。若独立插件支持 Kitty 图形，必须定义插件资产独立命名空间、坐标、遮挡和显隐/退出清理，并与中央场景组合；不能再调用一次 `set_scene` 覆盖已有 Pane 的图片。图形字段和 source/format 属于冻结合同。

### 本地 / 远程判断

`ClientEndpointId::is_local()` 只检查 enum 为 `Local`（`src/client/endpoint.rs:74`）；旧式 `herdr --remote` 客户端进程还通过 `HERDR_REMOTE_KEYBINDINGS` 标识（`src/client/handshake.rs:34`）。因此不要只凭 `is_local()` 就证明工作区与用户当前主机共享文件系统；明确区分保存的 SSH endpoint 与 remote-client 进程，功能首轮只能按确认的本地范围启用，切换到不可用端点保留终端连接。图形文件传输已有同样的共享文件系统考量（`src/client/handshake.rs:70`）。

### 受保护行为与验证参考

保护旧协议 fixture、连接建立、不同客户端的工作区/标签选择与 Tab 几何所有权、原有 popup 模态行为、按键和鼠标 release、中央图层及旧/远程端点隔离。新增行为验证应覆盖：双客户端不同 Space/Tab 和各自插件实例；首 Pane 交换/缩放、快速切换及乱序；启动、隐藏、退出、窄屏和重连；慢接收端或帧被覆盖；插件按键/鼠标按下后改变焦点；远程连接和旧 server 无能力；带中央 Kitty 图片的叠层和清理。

可复用现有基线：`frozen_generation_one_handshake_decodes` 与 `frozen_generation_one_snapshot_decodes`（`src/protocol/endpoint.rs:281`、`:303`），`client_shell_graphics_payload_codec_is_frozen`、`server_endpoint_control_tag_is_frozen`、`client_shell_server_message_tags_are_frozen`（`src/protocol/wire.rs:2635`、`:2696`、`:2720`），`advertised_client_shell_method_shapes_stay_at_the_v1_contract`（`src/server/client_commands.rs:241`），`client_shell_tab_focus_changes_only_the_source_connection` 与 `client_shell_tabs_render_accept_input_and_resize_independently`（`src/server/headless/tests/mod.rs:1871`、`:2456`），`popup_owns_keys_text_paste_and_mouse_before_shell_controls`、`focus_loss_releases_held_pane_keys_before_reporting_focus`、`pane_mouse_release_survives_popup_open_transition`（`src/client/shell/tests/popup_focus_projection.rs:210`、`:409`、`:503`），以及 endpoint 重连与 generation 测试（`src/client/shell/tests/endpoints.rs:2602`、`:2630`）。

如扩大 Pane/客户端乘法路径，先后在相同固定几何运行 `./hako just bench-render-scale`，比较 1 与 15 个活跃 Pane 和后台工作区；具体保护行为仍需确定性测试。项目默认仅构建 Linux x86_64，不能把未运行的其他平台报为通过。

## Files found

- `src/client/shell/{state,config,preferences,composition,input,mouse,graphics}.rs`：客户端布局、偏好、合成、输入目标与图层。
- `src/client/{mod,shell_runtime,handshake,endpoint}.rs` 和 `src/client/endpoint/{registry,control,message_policy}.rs`：连接、协商、消息过滤、远程识别和 resize。
- `src/protocol/{endpoint,wire,surface_delta,surface_reuse}.rs`：Generation 1 冻结类型、版本化控制和增量帧例子。
- `src/server/{client_transport,client_shell,clients,render_stream}.rs` 和 `src/server/headless/{render,client_views,endpoint_requests}.rs`：连接级位置、排队、独立终端绘制和 API 桥。
- `src/client/shell/tests/popup_focus_projection.rs`、`src/client/shell/tests/endpoints.rs`、`src/server/headless/tests/mod.rs`、`tests/fixtures/endpoint-method-shapes-v1.json`：可复用的现有回归合同。

## Related specs

- `AGENTS.md`：稳定端点、运行时与客户端边界、性能和 Linux 默认构建范围。
- `.trellis/spec/trellis-plus/index.md`、`architecture.md`、`development.md` 和 `.trellis/spec/guides/cross-layer-thinking-guide.md`。
- `.trellis/tasks/archive/2026-12/12-09-docked-plugin-workspace/{prd,design}.md` 和 `.trellis/tasks/archive/2026-12/12-09-docked-plugin-host/{prd,design,implement}.md`。

## Caveats / Not Found

- 本研究是静态代码审阅，未修改产品代码、构建、运行测试或性能基准。确切编码、单独实例的 API 授权和生命周期仍需实施设计与验证。
- 未发现可直接复用的独立于 Tab 的完整客户端插件 surface；现有独立终端绘制函数（`src/server/render_stream.rs:577`）不等于已有完整生命周期、协议、上下文或图层方案。
- 如果已有远程连接场景的“本机”含义与需求不同，须以经过明确确认的工作区来源处理，不得猜测或读取同名本地路径。
