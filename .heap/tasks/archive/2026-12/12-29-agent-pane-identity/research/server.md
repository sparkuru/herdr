# 服务端身份链路调研（server）

范围：服务端 `pane.report_agent_session`、回调租约、事件接收/持久化/冷启动、前台会话身份证据与服务端拦截。未运行本机构建、测试、格式化或任何远程命令；仅静态阅读源码。未读取对话正文、凭据或用户目录。

## 1. 结论摘要

- **回调租约只证明“报告来自哪个终端的 PTY helper、由哪个 controller/generation 绑定”，不证明“报告属于当前终端的前台进程或会话”。** 共享后台/继承环境中 `HERDR_PANE_ID`、`HERDR_TERMINAL_ID`、`HERDR_SOCKET_PATH` 可以同时指向同一个错误窗格；helper 的 pane/terminal 双字段校验和 server 的租约校验仍会通过。
- **服务端目前没有独立的“前台真实会话身份”来源。** 它能看到终端检测到的 Agent、前台进程组/进程快照（平台实现不一）以及回调连接来自 helper，但拿不到原生会话 ID 与前台进程的可靠绑定；native session ID 仍来自 hook 上报的 `agent_session_id` / `agent_session_path`。可行方向是把“上报内容”与“实际连接进程/当前前台 job”做服务端验证，而不是继续比较 pane、terminal、socket 字段。
- **同一 Agent 多窗格存在明确的覆盖路径。**
  - `set_agent_session_ref_for_session_start` 对 Codex/Claude 等非 full-lifecycle source 不要求 `process_present`（`src/terminal/state.rs:1664-1666`、`1719-1783`）；检测为 Shell（`detected_agent == None`）或不冲突的同一 Agent 时都可写入。
  - `session_start_source` 由上报方自报；Codex 的 `startup` 被允许替换已有会话（`src/terminal/state.rs:1578-1610`、`5259-5291`）。因此来自另一窗格的 Codex SessionStart 若携带 `startup`，可把当前窗格的会话槽覆盖掉。
  - 服务端没有跨终端的会话所有权索引；相同会话 ID 可同时存在于多个终端，冷启动去重按快照遍历顺序选第一个，不按已验证归属选（`src/persist/restore.rs:34-88`、`365-407`）。
- **状态上报可清空已有会话引用，且拒绝路径也会推进序号。** `set_hook_authority_at` 对接受的状态报告无条件执行 `persisted_agent_session = None`（`src/terminal/state.rs:987`），无 session ref 的报告会使旧绑定丢失（测试 `accepted_hook_report_without_session_ref_clears_previous_ref`，`src/terminal/state.rs:5116-5154`）；`accept_hook_report` 在后续归属/冲突检查之前执行（`src/terminal/state.rs:1784` 先于 `1810-1839`），被拒绝的冲突报告仍可推进 `hook_report_sequences`（测试 `src/terminal/state.rs:5157-5187`）。这与 PRD R2“无归属证据的事件不覆盖、不清空、不触发错误恢复”直接冲突。
- **`pane.report_agent_session` 的 scoped callback 不是强制门。** `integration::callback::resolve` 对不带 `herdr-callback-v1:` 前缀的 public pane ID 会直接返回 true（`src/integration/callback.rs:43-56`），随后 `integration_event_source` 仍按 public pane ID 解析（`src/app/api/pool.rs:40-55`）。因此经主 JSON socket 直接传 public pane ID 仍可绕过 supervised callback lease。旧集成/CLI/测试是否依赖这一点需要单独取舍。
- **冷启动目前只信任持久化的引用本身，没有持久化“已验证来源”。** 恢复时只校验 `terminal_id` 复用、source/agent allowlist、格式、`last_agent` 匹配、路径存在性、去重；错绑但格式合法的引用会被当作有效恢复参数（`src/persist/restore.rs:620-623`、`665-730`、`1001-1112`）。历史错绑数据不会被改写，但“无法确认时不自动续接”目前没有可判定的来源证据，需要新增可选持久化来源信息或明确兼容策略。

## 2. 当前链路（代码事实）

### 2.1 入口与作用域

- API 方法定义和参数：`src/api/schema.rs:129`、`src/api/schema/panes.rs:433-452`；是 UI 变更类 API 操作（`src/api/schema/operations.rs:203-204`）。
- 请求在分派前执行 `integration::callback::resolve`（`src/app/api.rs:990-1001`）。
  - scoped 地址格式 `herdr-callback-v1:<terminal>:<sha256(...)>`，地址摘要包含 `instance`、`generation`、`terminal`（`src/integration/callback.rs:13`、`31-39`）。
  - `resolve` 校验 terminal 存在、runtime 存在、`integration_event_source(id)` 匹配，以及 supervisor link 的 `accepts_callback`（`src/integration/callback.rs:60-73`）。
  - `accepts_callback` 要求 link `owned`、ticket `callback_home` 等于当前 state dir 的 home、controller 存在、地址等于当前 `instance/generation/terminal` 计算值，并再次向 supervisor `inspect` 查询 `owner == connection`、`generation` 相同、未退出（`src/platform/pty_supervisor/callback.rs:41-59`）。
- 回调 helper 在终端 supervisor 中创建（`src/platform/pty_supervisor.rs:139-143`）：
  - 子进程环境移除 `HERDR_CALLBACK_HOME`，保留 `HERDR_TERMINAL_ID`、`HERDR_PANE_ID`，把 `HERDR_SOCKET_PATH` 指向 per-terminal callback endpoint（`src/integration/callback.rs:99-120`、`src/pane.rs:238-264`）。
  - helper 只对五个 report 方法改写 `params.pane_id`；其他方法原样转发（`src/integration/callback.rs:20-29`、`159-185`）。改写前只检查原 `pane_id` 等于 launch pane 或 terminal（`src/integration/callback.rs:177-184`）。
- controller 每次 `acquire` 会 `callbacks.clear()` 并递增 generation（`src/platform/pty_supervisor.rs:201-220`）；只有通过 `Action::BindCallbacks` 才能把 route 绑定到当前 generation/owner（`src/platform/pty_supervisor.rs:264-271`；host 端校验 home/absolute socket/nonzero generation：`src/integration/callback.rs:143-156`）。`own()` 在 supervisor 拥有终端后尝试 bind（`src/platform/pty_supervisor/runtime.rs:932-946`；Windows 对应 `src/platform/windows_supervisor/runtime.rs:737-742`）。
- 接管/跨 session 导入要求 ticket 有可转移 callback，否则拒绝旧 host（`src/server/headless/takeover/source.rs:197-205`、`src/server/headless/takeover.rs:351-363`）。因此 legacy host 的 ticket 缺少 `callback_home` 时不会得到新 callback 路由。
- 主 socket 的非 scoped 路径：`resolve` 对 `state.terminals.get(value)` 不存在的情况直接通过；若 `value` 是 public pane ID（如 `w1:p1`），`state.terminals.get("w1:p1")` 为 None，最终允许。只有 `value` 直接以 terminal ID 指向 supervised 终端时才要求 scoped 地址（`src/integration/callback.rs:43-58`）。

### 2.2 报告接收与状态变更

`handle_pane_report_agent_session`（`src/app/api/panes.rs:1602-1644`）：

1. `integration_event_source(&params.pane_id)` 将 public pane ID、scoped 解析后的 terminal ID、pool alias 映射到内部 `PaneId`（`src/app/api/pool.rs:40-55`；pool route 的 `event_terminal_id` 见 `15-24`）。
2. `normalize_reported_agent_label`、`validate_optional_resume_argv`。
3. 在应用前计算 `report_is_newer = terminal.hook_report_is_newer(source, seq)`（`panes.rs:1616-1618`）。
4. `session_ref_from_report` 仅对官方 source/agent 对生成引用；非官方 source 返回 `None`（`src/agent_resume.rs:116-133`）。
5. 发出 `AppEvent::AgentSessionReported`（`src/events.rs:127-135`；`src/app/actions.rs:1609-1627` 调用 `terminal.set_agent_session_ref_for_session_start`）。
6. `applied = report_is_newer && session_report_applied(...)`；后者只检查当前 terminal 的 session ref 是否等于本次 session ref，或本次没有 session ref（`panes.rs:1635`、`1648-1657`）。
7. 只有 `applied` 时才把 `resume_argv` 交给 `report_agent_resume`（`panes.rs:1636-1643`）；`can_record_reported_resume` 只核对 source/agent 是否仍持有 hook authority 或检测到同 Agent（`src/terminal/state.rs:2134-2145`），不核对前台进程实例。

与 `pane.report_agent` 共用的状态路径 `HookStateReported`：

- 对 `is_reserved_native_state_source`（含 Codex/Claude）只调用 `set_agent_session_ref`，不建立 hook authority（`src/app/actions.rs:1557-1586`；`src/agent_resume.rs:163-176`）。
- 对其他 source 调用 `set_hook_authority_with_session_ref`（`actions.rs:1573-1582`）。`set_hook_authority_at` 会在初始化新 `HookAuthority` 前清空 `persisted_agent_session`（`src/terminal/state.rs:987-995`）；session ref 为 `None` 时会形成“authority 无 session + persisted 无 session”的空引用。

`set_agent_session_ref_for_session_start` 的关键校验（`src/terminal/state.rs:1654-1889`）：

- full-lifecycle source（pi/omp/mastracode/opencode/kilo/kimi，`src/detect/mod.rs:337-347`）有 `process_present` 门槛和 `SuppressedFullLifecycleHookReport` 代际逻辑（`state.rs:1667-1783`）。
- Codex/Claude 等不进入该分支：不要求 `process_present`；`known_agent_label_conflicts_with_detected_agent` 只在已检测到**不同** Agent 时拒绝（`state.rs:1891-1897`），检测为 `None`/Shell 或同 Agent 时可通过。
- 同一 source/agent 的不同 session ID 是否允许替换由 `session_report_allows_session_replacement` 决定（`state.rs:1578-1610`）；Codex 允许自报 `startup|clear|resume|compact`，Claude 允许 `clear|resume|compact`（`startup` 不替换），OpenCode 只允许 `select`（`state.rs:1583-1609`）。这些字符串均来自上报参数，不是服务端观测事实。
- 跨 source/agent 的冲突只有在 `foreground_agent_confirms_session_owner` 为真且自报 source 允许时才可接管（`state.rs:1810-1819`、`1899-1933`）；该确认实际只检查 `detected_agent` 与 `plan(...)` 存在，不验证当前前台进程谱系或实际会话。
- `accept_hook_report` 的序号规则：`seq: Some(n)` 要求严格大于该 terminal 内同 source 上次值；`seq: None` 在已有该 source 序号时被拒，但接受本身不记录无序号值（`state.rs:1935-1943`；`2147-2155`）。

### 2.3 持久化与自动保存

- 状态变更通过 `update_terminal_state_*` 设置 `self.session_dirty`（`src/app/actions.rs:1738-1843`）；pool route 分支同样处理（`1754-1769`）。
- headless 事件循环每轮调用 `app.sync_session_save_schedule()`（`src/server/headless.rs:532-534`），把 dirty 转成 `session_save_deadline = now + SESSION_SAVE_DEBOUNCE`（`src/app/session.rs:14-27`）；`SESSION_SAVE_DEBOUNCE` 为 5 秒（`src/app/mod.rs:48`）。写入在后台线程执行，结构化快照由 `SessionWriter` 原子保存；退出/ pane exit / handoff 另有 checkpoint/save（`src/app/session.rs:144-215`；`src/app/session.rs:121-142`）。
- `capture_terminal` 优先保存 `hook_authority.session_ref`，否则保存 `persisted_agent_session`（`src/persist/snapshot.rs:461-481`）。快照结构 `PaneSnapshot.agent_session` 只有 `source/agent/kind/value`，没有来源验证标记（`src/persist/snapshot.rs:118-166`）；`last_agent` 是检测观察，含 `source/agent/state/unix_seconds`（`145-151`、`502-509`）。
- 回调转发在 route 尚未绑定时最多等待 300ms，然后返回 `NotConnected`（`src/integration/callback.rs:197-207`）；没有重放队列。现有 hook 脚本通常吞掉连接错误并退出（如 Codex：`src/integration/assets/codex/herdr-agent-state.sh:86-98`）。handoff 的 `acquire` 会清空旧回调路由（`src/platform/pty_supervisor.rs:216`），新 controller 绑定前到达的报告会丢失。

### 2.4 冷启动

- 快照恢复时 `terminal_id` 只有在合法且未重复时复用，否则分配新 ID（`src/persist/restore.rs:620-623`；重复/失效修复测试 `1219-1261`）。public pane ID 可重新编号，并由 `public_pane_ids_by_old_raw` 映射。
- `saved_agent_session` 先要求 `last_agent` 与 session.agent 一致；`last_agent` 缺失时 `is_none_or` 为真（`restore.rs:665-673`），因此只有会话引用、没有前台检测记录的 pane 也能恢复该会话。
- `pane_restore_startup` 优先使用 `reported_resume`，否则用 `agent_session` 生成恢复计划（`restore.rs:1001-1052`）；`saved_reported_resume` 检查非空、source 合法性、last_agent 匹配和 `validate_resume_argv`（`1055-1067`）；native session 只接受官方 source/agent 对及合法 kind/value（`1079-1112`；`src/agent_resume.rs:178-197`、`328-350`）。Codex ID 的恢复参数固定为 `codex resume <id>`（`agent_resume.rs:212-214`），不会重放提示词。
- 去重 `ResumeReservations` 只在 cold restore 且有 `resume_agents_on_restore` 时初始化（`restore.rs:364-367`、`400-407`）；先处理可见 workspace/tab 布局顺序，再处理 pool（pool 按 terminal ID 排序：`src/persist/restore/pool.rs:77-81`）。相同 session/reported-resume 被链接成同一组（`restore.rs:34-88`），第一项占用，后续标记 `duplicate_agent_session`，不恢复元数据也不启动 Agent（`restore.rs:1034-1041`、`1104-1112`）。
- 无有效恢复计划但存在 last_agent/session/resume 时记录 warning 并只恢复 Shell（`restore.rs:711-725`，日志调用在 `721-724`）；路径型会话文件缺失时保留 unavailable terminal 和错误说明（`675-695`）；`resume_agents_on_restore` 关闭时也保留 Shell 语义（`800-809`）。

## 3. 已确认的服务端错绑/丢失路径

1. **租约模型没有绑定“实际连接进程”到前台 job。**
   helper 接受本终端 socket 上的连接，只验证请求里的 `pane_id` 字符串等于 launch pane/terminal；随后用 route 中的 terminal/generation 地址转发。它不读取连接方的 PID/进程谱系，也不检查连接方是否属于当前前台进程组。如果一个后台服务从窗格 A 启动后继承 A 的 `HERDR_PANE_ID`、`HERDR_TERMINAL_ID`、`HERDR_SOCKET_PATH`，它在 B 窗格工作期间发出的报告仍会以 A 的身份通过完整租约链。该结论直接来自 `src/integration/callback.rs:177-184`、`187-241` 和 `src/platform/pty_supervisor/callback.rs:41-59`。

2. **supervised 终端仍接受 public pane ID 的直接 API 报告。**
   `resolve` 只在目标值作为 `state.terminals` key 时检查 supervisor；public pane ID 不是 terminal ID，因而跳过租约检查（`src/integration/callback.rs:43-56`）。之后 `handle_pane_report_agent_session` 按 public pane ID 解析到同一终端（`src/app/api/pool.rs:40-43`）。这会绕过整个 scoped callback 流程；是否保留旧 CLI/测试兼容需要显式决定。

3. **Codex/Claude 报告缺少“前台 Agent 进程存在且属于本终端”的门槛。**
   `process_present` 只用于 full-lifecycle source；Codex/Claude 没有这个条件（`src/terminal/state.rs:1664-1666`、`1719-1783`）。检测状态为 Shell/`None` 或相同 Agent 时，无会话引用或初始会话引用都会写入 `persisted_agent_session`。在冷启动处 `last_agent == None` 也不会阻止恢复（`restore.rs:665-673`）。因此错误到达的 Codex/Claude 报告可以把会话写到无关的 Shell 窗格，并在重启时让该窗格执行 `codex resume <id>` / `claude --resume <id>`。这解释了“一个 Codex 原生会话引用在多项目/多窗格槽位间覆盖”的其中一条服务端路径。

4. **自报 `session_start_source` 直接授权替换，未绑定当前前台进程代际。**
   同 source/agent 下已有会话时，只要报告自报 `startup`/`clear`/`resume`/`compact`（Codex）或 `clear`/`resume`/`compact`（Claude），即可替换（`state.rs:1578-1610`、`5259-5291`、`5220-5256`）。服务端没有比较“上次绑定时绑定的前台进程”和“本次报告的前台进程/进程代际”，也没有要求旧进程退出。因此其它窗格的 `SessionStart(startup)` 可以合法地通过替换分支。

5. **同一 Agent 多窗格没有 live 全局会话唯一性。**
   每个 `TerminalState` 独立保存 `persisted_agent_session`；`conflicting_same_owner_session_ref` 只和当前 terminal 自己比较（`state.rs:1531-1556`）。同一原生会话 ID 可以同时写到两个窗格。冷启动时的 `ResumeReservations` 才去重，且按可见布局遍历顺序先到先得（`restore.rs:34-88`、`365-407`），不验证哪个窗格真正运行该会话；错的那个槽位若排在前面，会抢占恢复，真正的窗格只保留 Shell。

6. **无 session 的状态报告会清空已有引用，且拒绝也会推进序号。**
   - `set_hook_authority_at` 无条件清空 `persisted_agent_session`（`state.rs:987`），现有测试将其固化为预期行为（`5116-5154`）。如果这是为“旧 Agent 释放”设计的，它缺少来源/前台验证，不满足 R2 的“无归属证据不清空”。
   - `accept_hook_report` 在 owner conflict 和 replacement 检查之前执行并记录 seq（`state.rs:1784-1786` 先于 `1790-1839`），测试明确显示被忽略的冲突报告仍把 `hook_report_sequences` 推进到 21（`state.rs:5157-5187`）。错误来源的高序号报告不仅会污染当前槽位，还可能阻塞之后合法报告。
   - `pane.report_agent`/`pane.report_agent_session` 即使被业务层拒绝，`report_agent_resume` 在没有 `resume_argv` 时也返回 `Ok`（`src/app/api/panes.rs:1675-1676`）；集成无法区分“已拒绝”和“已接受”，也没有服务端诊断码。

7. **持久化/交接窗口会放大问题。**
   5 秒防抖窗口内错误报告已经留在内存/可能随快照写出；正常退出/崩溃前的恢复取决于上次 checkpoint（`src/app/session.rs:14-27`、`144-215`）。handoff 绑定时会清空旧 route 并最多等待 300ms（`src/integration/callback.rs:197-207`），这期间合法报告被丢弃且 hook 无重试，可能导致“重启恢复丢失”。`capture_terminal` 又优先取 `hook_authority.session_ref`（`snapshot.rs:461-481`），没有记录该引用来自哪个前台进程或是否经过验证。

8. **Message/值范围边界（次要但影响可诊断性）。**
   非官方 source 的 session ref 被 `session_ref_from_report` 丢弃（`src/agent_resume.rs:116-133`），但 `resume_argv` 仍可能通过 `can_record_reported_resume` 路径在 source/agent 匹配时被记录（`panes.rs:1635-1643`、`1666-1695`）；恢复时 `validate_resume_argv` 只限制形态（`agent_resume.rs:56-88`），不能证明 argv 与该会话一致。当前恢复顺序优先 `reported_resume` 而非 session ID（`restore.rs:1014-1018`），错绑的 `resume_argv` 会覆盖已验证的 ID 计划。该点与 R3“实际恢复参数”相关，建议一并纳入验收。

## 4. 服务端能可靠获得什么“前台真实会话身份”

### 4.1 现有可用事实

- `foreground_job(child_pid)` 已能在 Linux/macOS/Windows 获取前台 job（Linux `/proc` + foreground pgrp：`src/platform/linux.rs:371-383`、`482-561`；macOS：`src/platform/macos.rs:435-472`；Windows 为缓存快照：`src/platform/windows.rs:1879-1912`）。`runtime_hosts_agent` 已用该结果判断当前前台进程是否仍是对应 Agent（`src/app/agents.rs:449-469`）。
- Unix 本地 socket 已有 `SO_PEERCRED` 读取 PID 的能力（`src/platform/linux.rs:738-751`；macOS `953`；私有 supervisor control 连接已有 UID 检查 `src/platform/pty_supervisor/control.rs:115-137`），以及日志用的 peer 描述（`src/platform/unix_common.rs:425-442`）。但 callback helper 当前没有调用它，也没有把原始连接进程的 PID/启动时间/父链传给 server。
- 这些事实能确认的对象是“某个进程是不是当前终端前台 job 的成员”。**不能**从进程名、argv 或检测结果一般性地推导 native 会话 ID；只有 `codex resume <id>` 等少数启动参数恰好携带 ID，不能作为通用规则，也不应读取进程内存或对话文件来补造身份。

### 4.2 可行的独立证据（需新增采集，但不需要改原生应用）

- 在 callback helper（或 legacy 主 socket 接收点）接受连接时，用 `SO_PEERCRED` 记录连接方 PID、UID、进程启动时间基线（避免 PID 复用）及可验证的父链/进程组/会话/TTY 信息；在 helper 内与当前 tab 的 pane shell/前台 job 关系比较，而不是只比较 pane 字符串。
- 验证条件应至少包含：连接进程与目标终端在同一 Unix session/TTY（或同一前台 job），当前前台 job 仍识别为该 source/agent，且连接进程属于前台 job 的进程谱系（不是 pane shell 后台树、不是 helper 回收后的 detached 进程）。对 hook 脚本产生的子进程，沿父链/进程组检查应能在其还很短命时完成，或由 helper 在 connect 前/读首行时立即快照并连同请求传递。
- 只读进程证据仍需与上报内容交叉：`agent`/`source` 必须匹配前台 job 识别结果；`session_ref` 仍需来自原生 hook；不能因为前台是 Codex 就接受任意 Codex session ID。
- 局限/未决：
  - 共享后台或 app-server 若在当前终端前台 job 之外，PID/谱系校验可以拦住；若共享服务本身位于某窗格前台并代理另一窗格的会话，单靠进程谱系仍无法区分“代理”和“本窗格”。这需要原生前台通道（由真正前台客户端直接上报/转发 hook）或新协商协议，不能靠 cwd/焦点/时间猜测；必须先在隔离 lab 复现验证 Codex/Claude/OpenCode 的 hook 实际由哪个进程执行。
  - Windows 没有与 Unix 等价的终端前台 pgrp，`foreground_job` 是缓存进程快照（`src/platform/windows.rs:1879-1912`）；macOS peer PID 能力存在但需验证 hook 子进程链和启动性能。平台能力不足时必须选择 fail-closed 或明确标注降级，不得静默放行。
  - 跨 SSH/代理通过主 API socket 进入的报告可能以 bridge 进程为 peer，无法用原始 hook 进程证明；需按实际入口区分（终端内 helper vs 主机本地 API vs 远端客户端 API），不要把无法验证的入口当成已验证。

### 4.3 对“是否能可靠获取前台真实会话身份”的直接回答

**当前代码不能。** 现有服务端只知道 terminal/controller 租约和检测到的 Agent，不知道是哪条前台会话产生了报告；仅靠 pane/terminal/socket 比较在共享环境继承时必然同时通过。**在增加 Unix helper 侧 peer-PID/前台 job 证据后，可以在支持平台上可靠验证“某个报告来自当前终端的前台 Agent 进程谱系或直接 hook 子进程”，但会话 ID 仍必须由原生 hook 提供；对于同一前台进程/共享代理代发其他窗格会话的情况，服务端现有材料仍不足以区分，需要原生客户端侧提供前台会话通道或协商新协议。**

## 5. 服务端拦截设计建议（不改动现有代码，供方案确认）

1. **保留并强制租约，但把它降级为第一层而不是全部。**
   - scoped callback 继续校验 terminal/instance/generation/owner/exit；交接后必须在新 controller bind 后重新接受。
   - 对 supervised 终端，要求 report 走本终端的 scoped 路径；public pane ID 直接报告要么拒绝，要么明确只作为 legacy 兼容模式（见第 6 节兼容取舍），不能静默与 scoped 路径等价。
2. **在 ingress 增加来源证明，与当前前台 job 绑定。**
   - helper 在转发前捕获连接方进程身份（PID/start token/UID/TTY/session/父链或 job 关系）并在受认证的 helper→controller 通道中传给 server；server 用自身当前前台 job 与 terminal 状态独立复核，而不是信任请求体里的 pane/terminal。
   - 验证失败（无前台 Agent、Agent/source 不匹配、进程属于后台/已退出/其它终端、证据缺失或冲突）时：**不改写会话引用、不清空、不触发恢复、不推进 source 序号**；返回稳定错误码/诊断原因（不含 session ID、对话正文或凭据），并保持终端读写/状态可用。现有 hook 脚本不检查响应，兼容时可返回拒绝错误或安全 no-op，但必须保证没有状态变化。
   - 检测与进程探针不得放在 render/PTY hot path；按一次报告触发并限制扫描预算（复用现有 bounded process scan）。
3. **引入服务端会话归属状态机与跨终端唯一所有权。**
   - 每个终端维护已验证的 `(source, agent, session_ref, foreground_process_identity/epoch)`；session 写入/替换只接受经过来源验证的 session 报告。
   - `pane.report_agent` 等状态报告只能更新状态/元数据，不得改变或清空已有 session 绑定；清空只由明确的 release/clear（并同样验证来源）或已验证的前台 Agent 退出触发。不要复现 `persisted_agent_session = None` 的隐式清空。
   - 全局维护 `(source, agent, kind, value) -> terminal_id` 索引（覆盖可见 pane 与 pool）。若目标会话已绑定到另一个仍存活的终端/前台 Agent，拒绝冲突写入并保留现有绑定；仅在旧 owner 已确认退出/失去前台进程且新报告有验证证据时，允许转移并记录归属变化，不自动清空旧 pane 的历史字段（保留诊断/兼容）。冷启动去重使用该归属信息或确定性 owner，而非仅按布局顺序先到先得。
   - 同一终端内允许合法切换的判定必须基于“前台进程身份/会话切换证据 + 自报 `session_start_source`”联合条件；不能由另一窗格的一个 `startup` 事件替换当前已有绑定。旧前台进程仍存活时尤其要拒绝替换；旧进程退出后的新 `startup/resume` 才可建立新绑定。
4. **序号与拒绝顺序。**
   - 先验证来源、Agent、全局归属和替换条件，再更新任何 per-terminal/per-source 序号；被拒绝的冲突报告不得影响后续合法报告的序号。序号比较仍按 terminal+source 作用域保留，并考虑不同来源/多实例时钟不一致，必要时由服务端观察顺序约束。
5. **替代/扩展通道只在必要时协商。**
   - 如果现有 payload 无法提供足够来源信息（特别是共享代理执行 hook 的场景），新增独立 API 方法/能力（例如 `pane.report_agent_session.v2` 或 capability 字段）承载可验证的前台来源/回执；**不要**只给现有 `pane.report_agent_session` 增加可选字段并假设旧 server 会执行约束。旧 server 会忽略新字段并返回成功，这是现有稳定 endpoint 合同的禁止项（`.trellis/spec/trellis-plus/architecture.md` 稳定 endpoint 规则、`AGENTS.md` 166-177）。
   - 新方法必须由 server 明确 advertise（JSON API capability/status 或 handshake 相应字段，按现有实现选择），新集成未看到能力时不能把旧方法的成功当作“已校验来源”；可保留旧方法作为兼容 fallback，但要明确其安全等级。
6. **持久化与冷启动。**
   - 在 `PaneAgentSessionSnapshot`/恢复输入中新增可选、带默认值的来源验证标记/观测代际（保持旧 JSON 可读、旧代码忽略未知可选字段）；只保存经过验证的引用/恢复参数（含 `reported_resume` 与会话 ID 的一致性）。
   - 冷启动校验：稳定 `terminal_id`/pane 归属、source/agent allowlist、合法 kind/value、`last_agent` 与恢复计划一致、文件存在（path 型）、去重 owner、来源标记有效；任何缺失/冲突都保留 Shell并给出不含会话内容的诊断，不自动猜测、不按 cwd 补全、不重放提示词。
   - 历史快照：不重写、不删除原字段；是否自动续接缺少新来源标记的旧快照需要产品决策。按 PRD/design“无法确认时不自动续接”，建议默认保留 Shell 并保留元数据供人工检查；若要求旧快照仍自动续接，需明确接受历史错绑被继续恢复的残余风险。

## 6. 旧版与兼容边界

- **旧集成脚本（已安装的 Codex v10 / Claude v11 / OpenCode 等）**：在新 server 的 supervised 终端中，`HERDR_SOCKET_PATH` 被替换为 per-terminal callback endpoint，旧脚本无需改动即可继续发送原方法，helper 负责改写为 scoped 地址（`src/integration/callback.rs:159-185`、`src/pane.rs:238-264`）。只要服务端来源验证能在正常单终端流程确认 hook 来自当前前台 job，旧脚本可以继续工作；这是保持“正常用法/旧集成”兼容的主要路径。
- **旧 server / 旧 helper**：
  - ticket 缺 `callback_home` 的旧 host 不满足 `supports_callbacks`（`src/platform/pty_supervisor/callback.rs:8-10`；ticket 字段 `src/platform/pty_supervisor/runtime.rs:164-178`），跨 session takeover 已拒绝（`src/server/headless/takeover/source.rs:197-205`）；不能假装它有 scoped callback。
  - 旧 server 不理解新方法/新约束；新集成必须通过显式协商走新方法，不能静默依赖新字段。旧 server 与旧集成继续按旧行为工作，属于升级前的既有风险，不应由新客户端宣称已修正。
  - 为兼容旧 server/旧端点，不应改动 generation-1 frozen endpoint codec、现有 JSON 方法参数形状和已发布快照字段语义；新能力使用新名称或可选字段，并保持旧端可忽略非关键附加数据。
- **legacy/unscoped 路径的取舍**：`HERDR_PTY_SUPERVISOR=0`、旧 helper、主 API 直接传 public pane ID、手动 `herdr pane report-agent-session w1:p1`、CLI/测试都依赖当前无 scoped 的入口。强制所有 supervised report 走 scoped 并做进程验证会拒绝这些调用。建议：
  - 读写/终端控制等既有能力保持兼容；
  - 会话身份写入/清空在无法取得来源证据时拒绝并诊断（符合“不确认不清空/不覆盖”），但需要在实现前决定是否给旧/无 supervisor 模式提供显式 legacy 降级开关及验收豁免；不能既保留无验证直写又声称完成 R2。
- **在线交接/SSH**：
  - 交接时 helper 继续存在，controller 更改后 generation 递增、旧 route 清除并由新 server bind（`src/platform/pty_supervisor.rs:201-220`、`264-271`；takeover 绑定见 `src/server/headless/takeover.rs:297-317`、`group/destination.rs:287-299`）。新增的 peer/job 证明需在交接后按新 generation/owner 重新验证；旧 host 无 callback 的交接继续保持现有拒绝策略。
  - 远端 SSH 的集成在目标主机本地执行，peer/job 证据应在目标主机 server/helper 侧获取，不经客户端 endpoint 传递；不要改变 generation-1 客户端协议和冻结 fixtures。
- **已有状态**：旧快照必须可解析、可保留、不被自动改写；历史错绑数据不能因升级被回填/删除/静默清理。是否自动恢复旧快照需按第 5.6 的决策处理，不能只靠拒绝所有报告通过验收（PRD R3/R4、design 决策）。

## 7. 证据索引（主要文件）

- 入口/租约：`src/app/api.rs:990-1001`；`src/integration/callback.rs:13-75, 99-241, 143-185`；`src/platform/pty_supervisor/callback.rs:8-59`；`src/platform/pty_supervisor.rs:139-143, 201-271`；`src/platform/pty_supervisor/runtime.rs:164-178, 932-946`；`src/pane.rs:220-264`；`src/server/headless/takeover/source.rs:197-205`；`src/server/headless/takeover.rs:297-317, 351-363`。
- 解析/事件/状态：`src/app/api/pool.rs:15-24, 40-55`；`src/app/api/panes.rs:1559-1695`；`src/events.rs:117-143`；`src/app/actions.rs:1557-1627, 1738-1843`；`src/terminal/state.rs:894-1012, 1495-1610, 1629-1943, 2124-2186`；`src/agent_resume.rs:56-88, 116-133, 163-197, 199-350`。
- 持久化/恢复：`src/persist/snapshot.rs:118-166, 461-481`；`src/app/session.rs:14-27, 121-215`；`src/server/headless.rs:532-534`；`src/persist/restore.rs:34-88, 364-407, 620-730, 760-811, 1001-1112`；`src/persist/restore/pool.rs:70-129`。
- 进程证据：`src/platform/linux.rs:371-383, 482-561, 738-751`；`src/platform/macos.rs:435-472, 953`；`src/platform/windows.rs:1879-1912`；`src/platform/mod.rs:155-168`；`src/platform/pty_supervisor/control.rs:115-137`；`src/app/agents.rs:449-469`；`src/app/api/panes.rs:526-571`。
- 契约/验收依据：`.trellis/tasks/12-29-agent-pane-identity/prd.md:5-20`；`design.md:5-13`；`implement.md:3-14`；`.trellis/spec/trellis-plus/architecture.md:296-311`；`AGENTS.md:166-177`；`src/api/schema/panes.rs:433-452`；`src/api/schema/operations.rs:203-204`；现有回归：`tests/live_handoff/callback.rs:3-129`；`src/terminal/state.rs:5039-5315, 5780-6040`；`src/persist/restore.rs:1443-1707`。

## 8. 风险与未验证项

- 以上均为静态代码事实与由此推导的风险；未在隔离 lab 复现 Codex/Claude/OpenCode。特别是“hook 进程由前台 CLI 还是共享 app-server 执行”“hook 进程的 pgrp/session 是否始终等于前台终端 job”必须用 `implement.md` 的隔离快照场景验证，不能直接假定 PID 谱系方案不会误杀合法 hooks。
- Windows/macOS 的 peer 凭据、进程快照及时序竞争未验证；Windows 当前没有 Unix 式终端前台进程组，需要明确的降级/拒绝策略和平台验收。
- 旧快照/旧 helper/手工 CLI 依赖的无 scoped 直写与验证门槛存在潜在兼容冲突，需产品/验收决策；历史快照是否允许无新 provenance 自动续接也需明确，否则要么保留历史错绑恢复风险，要么让旧快照仅保留 Shell。
- 未读取真实用户会话、transcript、session JSON 或凭据，未对现有错误数据做判断；未运行任何测试，因此未覆盖实际客户端版本行为、交接竞态和性能开销。
