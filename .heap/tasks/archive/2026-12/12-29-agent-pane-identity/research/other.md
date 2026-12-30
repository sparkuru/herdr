# Claude Code / OpenCode 身份误报风险调查

范围：仅静态阅读任务提供的规范、集成资产、服务端归属逻辑与现有测试。未运行编译、格式化、测试、SSH 或任何远程命令，未访问外网、用户目录、真实配置或会话；未修改代码，只写本文件。结论中明确区分“代码可证的缺陷”和“需要 lab 真实验证的风险”。

## 结论摘要

- **Claude Code**：路由完全取自继承的 `HERDR_PANE_ID` / `HERDR_SOCKET_PATH`，`agent_id` 只排除子 Agent 的 SessionStart。服务端对 Claude 的 `clear`/`resume`/`compact` 替换不要求前台进程证据，因此继承窗格环境的嵌套/后台 Claude 进程在已有会话时仍可替换当前会话。另有一个确定的恢复缺陷：安装 matcher 和 source 归一化接受 `fork`，但服务端 Claude 替换白名单缺少 `fork`，导致 fork 后的新会话被静默丢弃。
- **OpenCode**：V2 TUI 插件按本地 route 选根会话，V1 TUI 插件按首个选择限定子树，服务端对 `opencode` 有 `opencode_cross_talk` 和未带序号的 `select` 延迟到进程出现后再生效，已有保护较强。但 V1 服务端插件 `herdr-agent-state.js` 仍把服务端全局事件（`session.status`、`session.updated`、工具/权限事件）直接报到 pane 环境，没有本地会话过滤；在本地 run/mini 服务同时有附加客户端时，对方会话可在本窗格尚无锚点前抢占身份。`herdr-tui-session.js` 的 `setup`/`tui` 也缺少与 `ownsLocalLifecycle()` 等价的非 TUI/共享进程角色检查（影响取决于 OpenCode V2 加载器是否会把 `cli.json` 插件载入共享进程，需要真实验证）。
- 两者与非 supervised/旧接口一样，最终只凭环境中的 pane/socket 或终端启动回调租约证明归属；supervised 回调租约能挡住跨终端的旧回调，但挡不住同终端环境被后台/嵌套进程继承。这属于 MA 的共享边界问题，不应在单 agent 资产里用 cwd/焦点/时间/进程名猜测。

## 现有保护与测试

### 共享服务端

- `src/app/api/panes.rs` 的 `handle_pane_report_agent_session` / `handle_pane_report_agent` 只按 `pane_id`、`source`、序号和会话引用更新状态；`session_ref_from_report` 对 Claude/OpenCode 仅取 `agent_session_id`（`src/agent_resume.rs:116-132`）。
- `src/terminal/state.rs:1578-1610` 的 `session_report_allows_session_replacement` 决定同 Agent 的不同会话 ID 能否替换已有引用；`conflicting_same_owner_session_ref` 在不在白名单时拒绝。
- 受监督终端由 `src/platform/pty_supervisor/callback.rs` 把私有回调地址绑定到 terminal/controller/generation，dispatch 时在 `callback::resolve`（`src/platform/pty_supervisor/callback.rs:41-75`）复核租约；旧的非 scoped 报告只允许非 supervised 终端（`:47-55`）。它验证的是终端启动实例，不是报告进程是否属于该终端前台。
- `src/terminal/state.rs:1163-1170` 的 `opencode_cross_talk`：OpenCode 进程在且已锚定不同会话时，忽略其他根的 full-lifecycle 报告。
- `src/terminal/state.rs:1681-1718`：未带 `seq` 的 OpenCode `select` 在尚未检测到 OpenCode 进程时先保存为待定替换，检测到进程后再生效（`opencode_tui_selection_anchors_after_process_detection` 测试覆盖）。

### Claude Code（v11）

- `src/integration/assets/claude/herdr-agent-state.sh:20-82`：只在 `HERDR_ENV=1`、有 socket 和 pane 时工作；仅接受 stdin 的 `SessionStart`；排除 Cursor 兼容 payload；`agent_id` 非空视为子 Agent 退出；发送 `pane.report_agent_session`，带 `session_id`、可选 `transcript_path` 和 `source`；序号为 `time.time_ns()`。
- Windows `herdr-agent-state.ps1` 同样过滤 Cursor、`hook_event_name`、`agent_id`，通过 CLI 上报并传 `session_start_source`；序号为毫秒。
- `src/integration/claude_settings.rs` 仅安装 `SessionStart`，matcher 为 `^(startup|resume|clear|compact|fork)$`，并移除旧的 working/blocked/idle/release 等 hook。
- 测试：`tests/cli/hooks.rs` 覆盖忽略旧 state 动作、子 Agent 的 Notification/SubagentStop、普通 SessionStart 上报 session id、Cursor 兼容；`src/integration/tests.rs` 覆盖 v9/v2 过期状态、Windows UTF-8 transcript path；`src/terminal/state.rs:5180-5256` 覆盖已有 Claude 会话时拒绝 startup 新 ID、接受 clear/resume/compact、拒绝跨 owner 替换。**没有** Claude `SessionStart` 带 `agent_id` 的 hook 测试，也没有 `fork` 替换测试。

### OpenCode（v13）

- `src/integration/assets/opencode/herdr-agent-state.js`：`ownsLocalLifecycle()` 只允许本地 `run` 或带 `--mini` 且非 `serve`/`web`/`attach`/`--attach=` 的进程；排除共享 server 和 TUI worker。`childSessions` 把已知子会话事件归到根会话；`session.created` 不单独上报（注释说明是 server-global）；`session.updated` 在 ID 与 `reportedRootSessionID` 不同时上报 `pane.report_agent_session`（无 source）。
- `herdr-tui-session.js`：V1 `tui(api)` 按本地 route 选首个根会话并维护 `boundary` 子树，按本地 `HERDR_PANE_ID` 发送 `select` 和状态；V2 `setup(api)` 用本地 `api.ui.router` + `api.data.session` 求根，带 generation/route 校验，队列重检归属，未带序号 `select` 报告根会话，状态事件聚合根及子会话 blocker。
- 测试：`herdr-agent-state.test.ts` 覆盖串行上报、去重、拒绝把其他根或 server-global created 当成选择、子会话重定向、run/mini 与 serve/web/attach/worker 区分、dual server 不报；`herdr-tui-session.test.ts` 覆盖 V1 根/子树、hydration 竞态、延迟/失败重试、V2 blocker 聚合、切换/销毁后的旧连接丢弃。`just integration-assets-test` 只运行这两个 JS 测试与共享 `herdr-agent-state.test.ts`；Claude hook 测试在 Rust `tests/cli/hooks.rs`。
- 文档 `docs/next/website/src/content/docs/integrations.mdx:198-204` 明确要求：更新后需重启共享 OpenCode server 与 TUI，否则旧 server reporter 可能覆盖 pane-local 状态；V2 Mini/headless 不提供 pane-local 生命周期。

## 确定缺陷与最小修复建议

### C1. Claude `fork` 会话无法替换当前会话（确定，恢复缺陷）

- 证据：matcher 接受 `fork`（`src/integration/claude_settings.rs:20`，测试 `install_scopes_claude_session_start_sources` 断言包含 `fork`）；`normalize_session_start_source` 也接受 `fork`（`src/agent_resume.rs:153-161`）；但 `session_report_allows_session_replacement` 的 Claude 分支只有 `clear|resume|compact`（`src/terminal/state.rs:1585-1588`）。因此已有 Claude 会话时，`source=fork` 的新 `session_id` 在 `conflicting_same_owner_session_ref` 处被拒绝；fork 出来的会话不会被保存，后续冷启动会续接旧父会话。
- 最小修复：在 Claude 白名单加入 `"fork"`，并在 `src/terminal/state.rs` 增加 fork 替换测试、在 `tests/cli/hooks.rs` 增加 `source`（尤其 `fork`）透传测试。风险低，不需要改协议或 hook 版本；若旧客户端也上报 `fork`，旧服务端原本会拒绝，属改善而非兼容破坏。

### C2. Claude 同 owner 替换缺少前台/进程归属约束（确定逻辑缺口；真实误报需 lab 触发）

- 证据：`set_agent_session_ref_for_session_start` 只对 `session_identity_only_integration` 要求 `process_present`（`src/terminal/state.rs:1795-1809`），OpenCode 的 full-lifecycle 有进程/锚点门控，而 Claude 既不在 `full_lifecycle_hook_authority` 也不在 `session_identity_only_integration`。只要某个进程继承了窗格的 `HERDR_PANE_ID` 并能连接 socket（或 supervised 终端的私有回调 socket），用 `hook_event_name=SessionStart`、`source=clear|resume|compact` 上报不同 `session_id`，就会通过 `conflicting_same_owner_session_ref` 并被写入 `persisted_agent_session`，不检查该终端是否仍有 Claude 前台进程或报告进程是否来自该终端。
- 现实入口：Claude Code 的 Bash/agent 工具派生的嵌套 `claude`、后台/daemon 启动的 Claude、旧会话重放等都会继承 pane 环境；Codex v10 曾用 `CODEX_THREAD_ID` 继承检查排嵌套会话，Claude hook 没有等价保护，只在 `agent_id` 存在时排除子 Agent。
- 最小修复建议（服务端权威，优先于在 hook 里猜环境变量）：
  1. 对 Claude 的“不同 `session_id` 替换已有同 owner 会话”要求当前终端确实检测到 Claude 前台进程，或沿用 OpenCode `select` 的做法，在进程尚未检测到时保存待定替换、检测到 Claude 后再提交；初始无会话绑定与同 ID 更新保持现有路径，避免拒绝正常冷启动。
  2. 若 hook 上报携带 `transcript_path`/原生会话证据，只把它作为该终端的补充校验，不用 cwd/时间/焦点猜归属；不要用最后一条会话或进程名替代终端证据。
  3. 回归：已有 Claude 会话 + 无 Claude 前台时的 resume/clear/compact/fork 应被拒绝或待定，不覆盖；前台 Claude 正常替换；旧客户端无 `source` 行为不变。注意现有 `claude_lifecycle_session_ref_replaces_existing_session_ref` 未设置检测状态，实施时需同步调整 characterization tests。
- 兼容风险：deferred 替换若在进程退出/重启中丢失，会退化为保留旧会话而不是错绑，符合“证据冲突拒绝写入”。该改动跨服务端状态机，建议由 MA 决定是否纳入共享边界修复。

### C3. Claude 测试覆盖缺口（确定）

- `SessionStart` 带 `agent_id` 的过滤没有测试（sh/ps1 都实现了但未被回归锁定）；也没有 `source` 透传、Windows 与 POSIX 行为一致性测试。
- 最小补充：`tests/cli/hooks.rs` 增加 `SessionStart` + `agent_id` 忽略、`SessionStart` + `source` 透传；`src/integration/tests.rs` 对 ps1 增加子 Agent/`source` 断言。仅测试变更，不改行为。

### O1. OpenCode V1 服务端插件会接受其他客户端/根的事件（确定逻辑缺口；触发依赖本地 run/mini 服务存在附加客户端）

- 证据：`herdr-agent-state.js:112-118` 的 `reportState` 对任意 `sessionID` 直接把 `reportedRootSessionID = sessionID` 并上报；event 分支中 `session.status`（`:184-191`）、`tool.execute.*`、`permission.*`、`question.*`、`session.idle`（`:193-210`）对事件里的任意会话都上报，只有 `session.updated` 用 `reportedRootSessionID` 做了去重；`chat.message`（`:146-151`）除了 `childSessions` 外也不验证是否本进程本地会话。`session.created` 被当作 server-global 只记录不报，但之后其他客户端的 `session.status`/`session.updated` 仍可进入上报路径。
- 影响：只要本地 `opencode run`/`--mini` 所在服务同时被另一个 TUI/客户端连接，对方会话的状态事件可能在本窗格还没有本地会话锚点时通过 `pane.report_agent` 或 `pane.report_agent_session` 抢先写入本窗格身份；已有锚点时，`opencode_cross_talk` 只能挡住进程在且已锚定不同根的情况（`src/terminal/state.rs:1163-1170`），且未带序号/首次绑定场景仍可能被污染。`session.updated` 之前无 `session_start_source` 的跨会话保护只覆盖已有同 owner 引用的路径（现有测试 `opencode_session_ref_without_start_source_does_not_replace_existing`），不覆盖首次抢占。
- 最小修复建议：
  1. 在 V1 服务端插件内明确“本窗格本地根会话”来源（例如仅由本地 `chat.message`/本地 `session.status` 首次建立，之后仅接受同一根及其子会话），忽略其他根的 `session.status`/工具/权限/空闲事件；`session.updated` 不单独建立或替换根会话。
  2. 若无法区分本地根，宁可不报并结合 TUI 插件/屏幕检测，也不把 server-global 事件直接绑定 pane；不要在服务端用会话先后或“最新”推断。
  3. 增加 JS 测试：附加客户端根会话的 `session.status`/`session.updated`/permission 事件先到、本地根后到，以及已有本地根时外来事件不能替换/清空状态。
- 注意：这需要理解 OpenCode V1 插件事件是否能在本地 run/mini 进程中与附加客户端共存；即使现实中仅本地单客户端，也应明确拒绝并记录，而不是依赖“没有别的客户端”。

### O2. OpenCode TUI 插件缺少显式进程角色/加载场景防护（确定保护弱于服务端插件；影响需真实验证 V2 加载器）

- 证据：`herdr-agent-state.js:121-133` 有 `ownsLocalLifecycle()` 拒绝 `serve`/`web`/`attach`/`--attach`/worker 且测试覆盖（`herdr-agent-state.test.ts` 的 “only local run and Mini own server lifecycle…”，以及 ”dual server entrypoint…”）；但 `herdr-tui-session.js` 的 `tui`（`:73-75`）和 `setup`（`setup` 开头）只检查 `HERDR_ENV`/`HERDR_SOCKET_PATH`/`HERDR_PANE_ID`，没有 argv/加载角色或 `api.ui`/`api.route` 形状的前置验证，测试也从未在 `serve`/worker/attach argv 或缺失 `api.ui` 下加载它。若 V2 在共享 server/TUI worker 中加载 `cli.json` 插件（或该进程继承了启动 pane 的环境），它会用启动 pane 的 `HERDR_PANE_ID` 上报当前 route 的 `select`/状态，造成跨 pane 误绑。
- 现有缓解：`docs/.../integrations.mdx:198` 声称 V2 lifecycle 由 pane-local TUI 执行；`setup` 若缺少 `api.ui.router` 会在首次 `syncSelection()` 抛错而不发送（因此共享 server 通常不会静默上报），但这是隐式行为而非显式契约，也没有测试。
- 最小修复建议：在 `herdr-tui-session.js` 的 `setup`/`tui` 入口显式拒绝非 TUI 角色（与 `ownsLocalLifecycle` 对齐的 argv/worker 检查）并校验 `api.ui.router.current`、`api.data`/`api.route` 的存在；不满足时静默返回而不是抛错；补充 V2 `serve`/worker/`--attach` argv 和缺 `api.ui` 时不发送请求的 bun 测试。该改动只收紧本地上报，未识别场景不降级旧兼容路径。

### O3. OpenCode 子会话根归属与旧 server 兼容风险（需验证/记录，不直接改服务端猜测）

- `herdr-agent-state.js:158-170` 的 `childSessions` 是服务端全局 Map，`reportState(state, rootSessionID)` 会把任意子会话事件的根设为 `reportedRootSessionID`；在切换根或旧子会话迟到事件时，可能上报旧根。当前服务端 `opencode_cross_talk` 在进程存在且已锚定时会忽略不同根，能挡一部分，但进程未检测/无锚点时仍进入待定逻辑。建议测试：本地根 A -> 切换 B -> A 的旧子会话 permission 迟到；子会话 `parentID` 链跨多个根；无锚点时子会话事件不得抢占 pane 身份。修复优先与 O1 的“本地根过滤”合并，不在服务端用“最后一条”或时间排序兜底。
- 旧共享 OpenCode server 进程（升级前内存中的旧插件）会继续上报 `pane.report_agent`/`session`；现有服务端只按 source/序号和锚点防护，不能识别旧插件版本。文档已要求重启 server 与 TUI。建议记录为已知兼容风险，接口层若需硬隔离需由 MA 引入带能力/角色/租约的可协商字段，不能让旧端静默忽略关键身份约束。

## 需要隔离复现/未覆盖的真实验证

以下不在本次静态调查中下结论，建议按 `implement.md` 的隔离 lab 步骤验证（不接触真实工作会话）：

1. Claude Code 真实 `SessionStart` 的 `source` 值（`startup/resume/clear/compact/fork`）及子 Agent 是否真的带 `agent_id`；嵌套 `claude` 进程是否继承 pane 环境并通过 hook 上报。验证 C2 误绑路径是否实际可触发。
2. Claude 后台/嵌套进程 `--resume` 与前台主会话并发，确认服务端是否阻止覆盖、是否需要 deferred 替换方案。
3. OpenCode V1/V2 实际加载器是否在共享 server/worker 加载 `cli.json`/`tui.json` 插件；多个 TUI 共享一个 server 时 V2 `select` 是否只到各自 pane；V1 local run/mini 是否有可附加客户端。
4. OpenCode 子会话/根切换、迟到 permission、删除会话、未检测到进程前的 `select` 竞态；旧 v12 server 进程与 v13 TUI 同时存在的行为。
5. 所有“无归属证据”的事件（缺 pane 环境、旧回调、跨终端 scoped 回调、共享后台继承环境）在服务端的拒绝/保留 Shell 行为与诊断是否一致。

## 建议的最小改动顺序（供 MA 合并决策）

1. Claude `fork` 白名单 + 回归测试（低风险、确定缺陷）。
2. Claude 替换的进程/前台归属门控（服务端状态机，需兼容性测试；可能复用身份-only deferred 机制，跨共享边界由 MA 统一评审）。
3. Claude hook 回归测试补齐（子 Agent `SessionStart`、source 透传、Windows 对等）。
4. OpenCode V1 server 插件过滤非本地根事件（JS 小修 + 测试），优先于新增服务端兜底。
5. OpenCode TUI 插件显式角色/API 形状守卫（JS 小修 + 测试）。
6. 若隔离 lab 证实现有 pane 环境/回调租约仍可被共享后台绕过，再由 MA 设计可协商的终端归属证明；不要用 cwd、进程名、焦点、时间或最后一条会话补齐。
