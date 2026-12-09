# Research: 右侧插件、文件与预览的验证和兼容边界

- Query: 三阶段实施应怎样选择测试、性能剖析与端点兼容验证，并遵循本 fork 的 Linux 默认构建范围？
- Scope: internal；静态阅读仓库与会话中的项目指令。
- Date: 2026-12-09

## Findings

### 约束与执行顺序

- 当前 fork 在开发和测试时默认仅构建 Linux amd64（x86_64），其他目标只在用户要求完整构建或发布时构建：AGENTS.md:69。该 fork 规则优先于冲突的上游通用规则。
- Unix 的 `just check` 依赖 `windows-lint`，后者执行 Windows 交叉目标 lint；因此常规 Linux-only 开发不能声称完整 `just check` 已通过：justfile:69，justfile:76。上游同时要求提交前 `just check`：AGENTS.md:214。若后续准备提交，应明确记录 Windows 部分未运行及原因，遵循 fork 的目标限制，并按提交消息对齐规则处理；不得为了绿灯修改检查或假报通过。
- 常用局部命令为 `./hako just test-one <filter>`、`./hako just lint`；前者调用 nextest，后者运行格式检查与宿主目标的所有 Cargo target 的 Clippy：justfile:34，justfile:44。默认 wrapper 资源限制与准备条件见 .trellis/spec/trellis-plus/development.md:5；是否具备 Docker、依赖缓存和 Linux x86_64 运行环境需实施时实际检查。
- 会话中的项目验证指令要求只在共享模块变化或用户明确要求时运行完整测试套件；若触发，`./hako just test` 包含 nextest、维护、UI 热路径、集成资产和文档合同检查：justfile:7。针对阶段实际 diff 选择最小有效范围；相关检查通过后，仅当新改动、失败或未解决的疑虑确有需要时再扩大或重复。
- 不为可逆低影响的变更写仅镜像实现的测试；本功能涉及输入路由、状态、布局和图形，需针对用户可观察行为及其失败路径做实质性回归测试。

### 端点、状态与性能合同

- 保持 Generation 1 命名 codec、字段及可达枚举 append-closed；不要通过改旧 fixtures、摘要或标签来放行不兼容变更。需要的新增能力使用独立协商能力、可选数据或新方法；旧端点缺能力时只禁用该功能，不影响连接或其他客户端：AGENTS.md:165，src/protocol/endpoint.rs:1。
- 必查现有合同测试包括 `frozen_generation_one_handshake_decodes` 和 `frozen_generation_one_snapshot_decodes`（src/protocol/endpoint.rs:262）、`client_shell_graphics_payload_codec_is_frozen`、`server_endpoint_control_tag_is_frozen`、`client_shell_server_message_tags_are_frozen`（src/protocol/wire.rs:2635，:2696，:2720），以及 `advertised_client_shell_method_shapes_stay_at_the_v1_contract`（src/server/client_commands.rs:241）。现有值摘要不能检测枚举末尾追加，仍需人工检查所有可达枚举：src/protocol/wire.rs:1863。
- 若变动同安装私有 wire 格式，需按 AGENTS.md:339 比较已发布 stable 与 preview 的协议版本并判断是否需要 bump；不要把本地 fork 的更新禁用政策或现有发布合同当成可随意改动的部分。
- 文件读取、Git 扫描、解码和高亮不得进入每 pane、每帧或每客户端的热路径；保持隐藏 pane 与 retained-render 的提前退出、缩短终端锁时间：AGENTS.md:120，.trellis/spec/trellis-plus/architecture.md:5。
- 如新增或扩大渲染、布局、背景缩放、PTY 或 fanout 的乘法路径，按相同固定几何在修改前后执行 `./hako just bench-render-scale`，对比 1 与至少 15 个填充 pane/Space，并按适用性覆盖后台 Space 与活动 pane；该配方调用已忽略的手工基准：justfile:102，src/server/render_scale_benchmark.rs:617。基准是行为测试的补充，不替代行为断言。
- 若实现包含符合项目定义的广泛重构或发布风险回归，在移动代码前记录受保护行为与特征测试；涉及身份／状态重构时使用项目已有对抗状态和不变量助手，按规则进行 roundtable：AGENTS.md:237。

### 按阶段选取的可复用测试与新增场景

1. **右侧宿主与插件。** 现有 `plugin_pane_open_uses_plugin_root_title_env_and_target_context`、`plugin_pane_open_popup_is_layout_neutral`、`plugin_pane_record_survives_pane_move` 分别覆盖启动上下文、原有 popup 和 pane 移动所有权：src/app/api/plugins/mod.rs:1915，:2372，:3751。新测试应实际验证独立右栏的打开／关闭、宽度、窄屏、鼠标/键盘焦点、插件退出与重启，以及 Tab/Space 切换时原终端布局和输入仍正确；继续保留旧 popup 的模态行为。
2. **目录与 Git 插件。** 使用临时目录和临时 Git 仓库覆盖 Space 间 pin 隔离与取消、当前 Tab 首个布局 Pane、Pane 交换/移动、Tab 缩放时仍依原布局、已有 cwd 的切换、非 Git 目录、不可读/失效路径及 Git 文件状态。Git 状态结果应对应 pin 或选中的 Pane 目录，不得误用另一仓库。异步读取与快速切换需要验证过期结果不会覆盖新 Space/Tab；若实现订阅，覆盖重连、events_lost 和权威状态对账：src/api/server/subscription_socket_tests.rs:273，:307。多客户端测试应验证各客户端独立 Tab/Space 与焦点投影：src/server/headless/tests/mod.rs:1867，:2071，:2130；Pane 跨 Space 移动现有基线：src/server/headless/tests/pane_move.rs:45。
3. **图片和文本阅读预览。** 保留 `popup_owns_keys_text_paste_and_mouse_before_shell_controls`、`pane_mouse_release_survives_popup_open_transition` 和焦点丢失时释放鼠标/按键的旧合同：src/client/shell/tests/popup_focus_projection.rs:210，:409，:447，:503。新增行为覆盖预览出现时右栏仍可选择，A→B 异步结果乱序、图片与文本相互切换、返回中间终端时关闭且后续输入正确、尺寸变化和终端底层未被替换；文本内容应覆盖 CJK/emoji、长行、空白、编码、二进制与截断。图片需覆盖背景／前景重叠、遮挡、关闭清理和不支持图形的终端；现有 `popup_terminal_keeps_own_graphics_and_hides_only_background_overlap` 和保留渲染测试是回归基线：src/client/shell/tests/graphics.rs:499，src/server/headless/tests/pane_graphics.rs:8。

常用过滤示例（实施时按实际变动运行，而非一律全跑）：`./hako just test-one plugin_pane_open`、`./hako just test-one client_shell_tab_focus_changes_only_the_source_connection`、`./hako just test-one popup_owns_keys_text_paste_and_mouse_before_shell_controls`、`./hako just test-one client_shell_graphics_payload_codec_is_frozen`、`./hako just test-one advertised_client_shell_method_shapes_stay_at_the_v1_contract`。

### 原生交互与文档验证

- 这是终端界面，适当使用隔离的 Herdr 会话验证可见区域、拖拽、鼠标、按键、长文、预览与 Kitty 图片，浏览器测试不是替代品：.trellis/spec/trellis-plus/development.md:19。外层终端是否支持 Kitty 会影响图片显示；本地图片图形机制的现状和限制见 docs/next/website/src/content/docs/configuration.mdx:537。
- 从已运行的 Herdr 内测试新构建时，按项目规则清除 `HERDR_SOCKET_PATH` 与 `HERDR_CLIENT_SOCKET_PATH`，避免误连已安装稳定服务：AGENTS.md:241。仅清理本次测试创建的隔离资源，不修改其他会话或用户文件。
- 用户可见行为按项目规则更新未发布的 docs/next，并运行适用的 `./hako just docs-contract-test` 与文档约束；常规功能开发不修改 preview 快照、已发布版本或 next CHANGELOG：AGENTS.md:299，justfile:133。

## Files found

- `AGENTS.md`：fork Linux 构建策略、客户端/服务端边界、端点兼容、性能及测试规则。
- `justfile`、`hako` 与 `.trellis/spec/trellis-plus/development.md`：可用命令、容器与 Linux/Windows 检查关系。
- `src/protocol/endpoint.rs`、`src/protocol/wire.rs`、`src/server/client_commands.rs`、`tests/fixtures/endpoint-method-shapes-v1.json`：端点协商、冻结 codec、标签和方法参数合同。
- `src/client/shell/tests/popup_focus_projection.rs`、`src/client/shell/tests/graphics.rs`、`src/server/headless/tests/pane_graphics.rs`：焦点、释放事件、图像遮挡和 retained-render 基线。
- `src/server/headless/tests/mod.rs`、`src/server/headless/tests/pane_move.rs`、`src/app/api/layouts.rs`、`src/api/server/subscription_socket_tests.rs`：多客户端、布局、Pane 移动及订阅恢复基线。

## Related specs

- `.trellis/spec/trellis-plus/index.md`、`.trellis/spec/trellis-plus/development-principles.md`、`.trellis/spec/trellis-plus/development.md`、`.trellis/spec/trellis-plus/architecture.md`。
- `.trellis/spec/guides/cross-layer-thinking-guide.md`：跨数据源、状态、事件与显示的边界和合同。

## Caveats / Not Found

- 以上均为静态调研；本次未运行构建、测试、基准或真实终端交互。示例过滤器只能证明对应现有合同，不能替代之后为新行为添加的测试。
- 未发现现成“非模态中间文件预览并保持右栏输入”的完整测试或即用控件；应在实现后按明确验收场景验证。
- Linux 通过不能证明 Windows、macOS 或不支持 Kitty 图形的终端已验证。用户当前只要求默认 Linux x86_64 开发/测试，其他目标不得因此被误称为通过。
