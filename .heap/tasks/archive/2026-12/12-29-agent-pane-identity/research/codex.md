# Codex 前台归属与 Hook 防误报调研

## 范围与证据边界

- 只读分析当前仓库及本地 Git 历史；未运行 Codex、Herdr 或测试，未查看用户目录、配置、实际会话或对话正文。
- 任务给定事实：Codex CLI 0.180.0；前台 Codex 进程继承的环境正确；Hook 疑似在 `managed app-server` 中执行，继承了另一窗格启动的共享守护环境。
- 仓库不含 Codex CLI 源码。以下关于 Codex 的字段只引用仓库集成已实际使用的字段，不假设其他 Hook/API 字段存在。
- 仓库中可证实的 Codex Hook 输入字段只有：`hook_event_name`、`session_id`、`transcript_path`、`source`；环境字段只有 `CODEX_THREAD_ID`、`HERDR_ENV`、`HERDR_SOCKET_PATH`、`HERDR_PANE_ID`、`HERDR_TERMINAL_ID`、`HERDR_CALLBACK_HOME` 等（见下文）。除此之外的字段一律视为未证实，不能写入实现。

## 结论摘要

1. **当前错位路径是“Hook 环境 → 会话报告 → 服务端按 pane 接受 → 单槽持久化 → 按槽恢复”。** 服务端从未验证报告进程是否属于该 pane 的前台 Codex，也没验证 `session_id` 是否由该前台进程持有。
2. **在共享 app-server 继承错环境时，pane、terminal 和 socket 可以同时“自洽地错”。** 共享 daemon 若在窗格 C 启动，就合法持有 C 的私有回调 socket 和 `HERDR_PANE_ID=C`；它的 Hook 为窗格 B 的对话发送 C 的地址时，现有租约也会通过。因此比较环境中的 pane/terminal/socket，或比较它们与前台窗格是否一致，都不足以证明线程归属。
3. **仓库内可证实的可靠前台证据只有“进程身份 + 窗格前后台归属”**：pane shell PID 的内核前台进程组、进程 PID+启动令牌、进程会话/进程组、Codex 进程识别。`session_id` 来自 Hook 载荷，本身不带前台归属。
4. **共享 managed app-server 下的前台 thread id 途径：**
   - 当 Hook 报告进程确实位于该窗格前台 Codex 进程的进程链内（例如直连/内嵌 stdio app-server 路径），可靠：用进程实例链 + 前台进程组校验后接受 `session_id`。
   - 对 Herdr 自己发起或能从前台进程显式命令行确认的 `codex resume <id>`，可靠知道该 pane 的目标会话 ID；但这只覆盖显式恢复，不覆盖新会话和 Codex 内部的会话切换。
   - **对共享 managed app-server 中的新会话和会话内切换，仓库现有 Hook 字段和服务端接口没有可证实的前台→thread id 关联。** 不能从 cwd、时间、焦点、进程名、最近 transcript 或 `HERDR_*` 推导。若要正面覆盖这一场景，需要 Codex 侧提供前台/客户端归属信息，或引入经过协商的新接口；当前不得编造字段或默认存在。
5. **Hook 防误报方案**应是服务端为权威的 provenance 校验：只接受能证明来自该窗格当前前台 Codex 进程实例的 Codex 会话报告；来源不明、冲突、共享 daemon 或旧进程残留的报告一律不改写、不清空、不触发恢复；把旧的无来源 Codex 引用视为不可自动恢复（保留记录/保留 Shell，不删除历史数据）。

## 1. 当前真实路径（仓库证据）

### 1.1 前台进程的环境由 Herdr 正确注入

`src/pane.rs:220-265` 的 `apply_pane_launch_env`：

- 启动新 pane 时移除外层继承的 `CODEX_THREAD_ID` 等代理身份变量（`src/pane.rs:223-234`）。
- 设置 `HERDR_ENV`、基础 socket 变量；在 supervisor 终端上设置 `HERDR_TERMINAL_ID`、`HERDR_CALLBACK_HOME`（`src/pane.rs:238-248`）。
- 按 `PaneLaunchIdentity::Managed` 设置 `HERDR_WORKSPACE_ID`、`HERDR_TAB_ID`、`HERDR_PANE_ID`（`src/pane.rs:250-260`）。

因此前台 Codex 进程本身的环境能正确指向自己的窗格；这正是任务给定事实与代码一致之处。

### 1.2 回调租约只证明“从这个终端的路由进来”

`src/integration/callback.rs:41-75`：

- 私有回调地址含 terminal、代次和实例摘要；`resolve` 在分发时核对 terminal、runtime event source 和 supervisor 的 `accepts_callback`。
- 租约检查的是**终端/控制者/代次**，不是“报告线程属于该终端前台对话”。

共享 daemon 在窗格 C 启动时，拥有 C 的 `HERDR_SOCKET_PATH`/`HERDR_CALLBACK_HOME` 和私有回调地址；它为别的窗格发报告时，路由校验会自然按 C 通过。租约无法识别这类来源错位。

### 1.3 Hook v10 的行为与局限

`src/integration/assets/codex/herdr-agent-state.sh`（Windows 为同目录 `.ps1`）：

- 只处理参数 `session`（`15-18`）。
- 要求 `HERDR_ENV=1`、非空 `HERDR_SOCKET_PATH`、非空 `HERDR_PANE_ID`（`20-22`）。
- 读取 stdin JSON，仅接受空或 `SessionStart` 的 `hook_event_name`（`51-53`），要求非空 `session_id` 和 `transcript_path`（`57-61`）。
- 若继承的 `CODEX_THREAD_ID` 非空且不等于 `session_id` 则退出（`62-64`）。这是对嵌套 Codex 的抑制，**不是**前台归属证明：当共享 daemon 没有该变量，或值碰巧相同，检查不会拦住。
- 通过继承环境中的 `pane_id` 和 `socket_path` 发送 `pane.report_agent_session`（`68-95`），不携带报告进程身份或前台证据。

### 1.4 服务端未验证 Codex 前台归属

`src/app/api/panes.rs:1602-1644` 的 `handle_pane_report_agent_session`：

- 用 `integration_event_source(&params.pane_id)` 解析 pane（`1607`）；supervised 路径的私有回调已被 `callback::resolve` 改写为目标 terminal。
- 只检查 agent 标签和可选 resume argv；构造 `session_ref` 后直接发 `AppEvent::AgentSessionReported`（`1619-1634`）。

`src/terminal/state.rs:1654-1888` 的 `set_agent_session_ref_for_session_start`：

- 检查序号单调（`1784`）、已检测 agent 标签冲突（`1787`）、会话 owner 冲突（`1810-1820`）等。
- Codex 的 `startup | clear | resume | compact` 被列为允许替换会话来源（`1578-1593`）。因此共享 daemon 的错误报告只要序号更新、来源合法，就能替换当前槽位。
- 所谓 `foreground_agent_confirms_session_owner`（`1922-1933`）只检查 `detected_agent` 标签和 `agent_resume::plan` 存在，并不是当前进程/前台组证据。

### 1.5 持久化与冷启动把错误槽位放大

- 每个 `TerminalState` 只有一个 `persisted_agent_session` 槽位（`src/terminal/state.rs:142`），报告成功即覆盖（`1864-1872`）。
- 保存后，`src/persist/restore.rs:659-710` 按该槽位决定恢复；无有效引用时只警告并保留 Shell（`711-725`）。`src/agent_resume.rs:199-214` 为 Codex 生成 `codex resume <id>`。
- 于是错误归属不只写错一个窗格，还会让被写错的窗格按别人的 ID 恢复，并让真正窗格失去可恢复引用。

### 1.6 仓库已有的可靠前台事实

- 前台 job/进程：`src/detect/mod.rs:363-381` 调用平台 `foreground_job`、`foreground_process_group_id`。Linux 读取 `/proc/<shell>/stat` 的 tpgid（`src/platform/linux.rs:678-683`）；macOS 读取 `e_tpgid`（`src/platform/macos.rs:525-550`）；Windows 有独立前台 job 选择逻辑。
- 进程实例身份：`process_start_token`（Linux `src/platform/linux.rs:696-702`，macOS `src/platform/macos.rs:931-945`）。
- 进程存活于 pane 会话/进程组：`live_pane_process_group`（Linux `src/platform/linux.rs:703-720`）。
- 进程环境读取目前只解析 `HERDR_AGENT=...`（`src/platform/mod.rs:753-770`，Linux `src/platform/linux.rs:812-823`），并没有读取或信任任意客户端环境作为归属。
- 挂起问题指示器已采用“前台 Codex owner = pid + start token，并绑定到内核前台组和 pane session”的轻量缓存模型（`src/pane/agent_detection.rs:13-17,110-171`），可作为 Codex 报告 provenance 校验的现有模式参考。
- 平台能力缺口：Linux/macOS 有 `socket_peer_pid`（`src/platform/linux.rs:738-751`，`src/platform/macos.rs:953-966`）；当前 Windows 平台未提供等价的 socket peer PID helper，不能假定所有平台都能从服务端直接取得报告进程 PID。

## 2. 共享 managed app-server 下的失败因果

设窗格 C 启动共享 managed app-server，窗格 B 的前台 Codex 使用它：

1. C 中的 daemon 继承 C 的 `HERDR_PANE_ID=C`、C 的 `HERDR_SOCKET_PATH`/私有回调地址，以及 `HERDR_TERMINAL_ID=C`。这三者与 C 完全自洽。
2. B 的前台 Codex 进程环境是正确的 B，但它的 Hook 在 daemon/命令子进程中执行，拿到的是 C 的环境和 stdin 中 B 对话的 `session_id`。
3. Hook 发往 C 的 socket；租约验证 C 的 terminal/代次/控制者，通过；服务端看到 `pane_id=C`、来源 `herdr:codex`、合法 `SessionStart` 与序号，按 C 接受并覆盖 C 的会话槽位。
4. 若多窗格共用同一 daemon，它们都会写 C；若 C 原来有自己的 Codex 会话，也会被覆盖。重启后 C 恢复别人的会话，B 没有引用或恢复 Shell。
5. 因此，“Hook 环境中的 pane/terminal/socket 是否与目标一致”不能修这个问题：错绑时它们彼此一致；比较私有租约也只能证明访问了 C 的终端。必须增加**前台进程归属证据**。

## 3. 从前台可靠确定 thread id 的途径评估

| 途径 | 可用的仓库字段/系统事实 | 能证明什么 | 共享 managed app-server 下的判定 |
| --- | --- | --- | --- |
| A. 报告进程链属于该 pane 当前前台 Codex | 服务端已有前台进程组、shell PID、`process_start_token`、`live_pane_process_group`；Hook 报告进程 PID 可由传输凭据或显式报告标识取得 | 报告执行在该 pane 当前前台 Codex 进程/其后代内，因此报告里的 `session_id` 属于该前台进程 | **直接/内嵌 `app-server --listen stdio://` 路径可靠**。共享 managed daemon 不是前台 Codex 的后代，必须拒绝。强制 `--no-daemon` 会改变用户正常用法，不能作为唯一方案。 |
| B. 显式恢复命令的会话 ID | `persisted_session_from_launch_args`/`agent_resume::plan`（`src/agent_resume.rs:135-151,199-214`）；前台进程 argv/cmdline 已可由平台前台 job 读取 | Herdr 主动启动/冷启动或用户显式 `codex resume <id>` 时，该 pane 的目标 thread id 已知，且可绑定到前台 Codex 进程实例 | **只覆盖显式恢复**。可作为一种合法正证据（要求参数严格匹配、前台 Codex 进程实例存活），但不能覆盖新会话或 Codex 内切换对话；不能把 `resume` 参数当成任意 Hook 报告的兜底。 |
| C. Hook/前台环境中的 `HERDR_*` 比对 | 前台进程环境正确，Hook 环境可能错误 | 只能证明路由标识一致或不一致；相同标识可由共享 daemon 合法继承 | **不可作为归属证明，也不能单独拒绝/接受**。错误场景下 pane/terminal/socket 三者对 C 完全一致。 |
| D. `transcript_path` 与前台进程关联 | Hook 载荷已有非空 `transcript_path`；仓库没有证据表明前台 TUI 进程持有该文件句柄或写入它 | 若前台进程确实打开该文件，可由文件描述符建立关联；目前未证实 | **当前不可靠，不能直接实现**。在 managed app-server 中更可能由 daemon 写 transcript。需要隔离元数据实验证实；禁止读取对话正文来猜测。 |
| E. 前台进程环境里的 `CODEX_THREAD_ID` | 仓库只证明 Codex 会把它传给部分子进程/Hook 环境，Herdr 启动 pane 时会移除外层值；当前平台环境读取只解析 `HERDR_AGENT` | 若 0.180.0 前台 TUI 进程自身始终携带当前 thread id，可与 Hook 的 `session_id` 相等比较；但线程切换时环境是否更新、各平台 `/proc`/sysctl 是否可见均无证据 | **未证实，不得依赖**。不能把“前台环境正确”解释为已证明前台进程存在当前 `CODEX_THREAD_ID`。若后续隔离实验只读确认该事实，它可作为无需新字段的原生前台通道；否则不能编造。 |
| F. 原生前台协议通道 | 仓库内前台可见的原生信号只有 OSC 7501 状态（`src/pane/osc.rs:560-663` 只解析 state/app/id/message，且不保存/识别 thread id）和进程/前台组信息 | 目前没有可查询 thread id 的仓库接口；OSC 7501 不提供该字段 | **当前不存在可复用通道**。需要 Codex 侧新增前台客户端身份或 Herdr 显式协商扩展；在此之前不得假设存在 `thread_id`、`client_pid`、`tty` 等字段。 |
| G. cwd、启动时间、焦点、最近会话、进程名、目录匹配 | 无 | 会与同目录多终端、并发启动、切换对话和共享 daemon 冲突 | **明确禁止**。历史未合并分支 `0d01f7c5`/`409d7ad4` 的按 cwd + 2 秒轮次时间匹配并凭已有所有权打破平局，违反本任务设计约束，不能复用。 |

### 对历史尝试的结论（本地 refs，可避免重复踩坑）

- `db7b9a3b`（`origin/issue/4649-codex-daemon-session`）：服务端检查报告 socket peer PID 与进程链，要求 Hook 进程链经过 pane shell 和前台 Codex，并对 managed daemon 返回拒绝；同时给 `agent start`/resume 注入 `--no-daemon`，还隔离旧 Codex 引用。其**进程实例/前台归属/隔离思路可借鉴**，但：强制 `--no-daemon` 改变用户用法、共享 daemon 下全部拒收、macOS 链读取当时直接返回 `None`、不是完整 R2 正路径。
- `0d01f7c5`、`409d7ad4`（`origin/issue/4649-codex-session-timing`）：Hook 改用无 pane 的 `agent.report_session`，服务端按 cwd + 轮次开始时间窗口匹配，平局时按已所有权打破。问题：依赖禁止的 cwd/时间猜测；同目录并发/同时启动会产生歧义；不能建立前台进程归属。
- `4d93f6eb`：从 `transcript_path` 读取对话 JSONL 跟踪轮次（后来被移除）。本任务排除读取对话正文，不应恢复该方案；从中最多只能确认 Hook 载荷字段，不能作为归属证明。

## 4. Hook 防误报方案

目标：任何无归属证据或冲突的 Codex 报告都不能改写、清空或触发恢复；同时不误杀可靠的直接/显式恢复路径。服务端必须独立执行校验，不能只依赖 Hook 自觉。

### 4.1 服务端权威校验（核心）

在将 Codex `pane.report_agent_session`（以及任何后续等价方法）送入 `AgentSessionReported` 前增加 provenance gate：

1. **绑定当前 pane/终端的有效租约**：保留现有 `callback::resolve`/事件来源解析；它只提供“报告来自该终端的受信入口”，不单独作为归属结论。
2. **取得报告进程实例**：从本地传输凭据取报告 PID（Linux `SO_PEERCRED`、macOS `LOCAL_PEERPID` 已有平台能力；Windows 需先实现并验证命名管道客户端 PID 获取，缺能力时拒绝绑定而非信任环境字段）。若接口显式携带报告 PID，必须与传输凭据/平台事实核对；不能只信载荷自报。
3. **取得该 pane 当前前台事实**：
   - 用 pane shell PID 查内核前台进程组；避开仅有 `child-groups` 推断的环境（该模式没有内核前台证明）。
   - 在 foreground job 中识别 Codex 进程（沿用现有 `probe_foreground_process`/agent 识别），记录其 PID + 启动令牌（`ProcessInstance`）。
   - 校验前台组、进程实例、shell/session 归属仍然有效，且不是被替换的旧 PID。
4. **要求报告进程属于该前台 Codex 进程链**：报告进程沿父进程链可到达该 pane shell，且链上包含当前前台 Codex 进程实例；允许内嵌 `stdio://` app-server 作为该进程链的一部分，但拒绝位于 pane 之外/与前台无祖先关系的共享 managed daemon。链上出现多个相互冲突的 Codex 进程实例、或启动时间顺序不合法时拒绝。
5. **会话替换规则收紧**：
   - 只有 provenance 通过的报告才能写入或替换该 pane 的 Codex 会话。
   - 对同一进程实例收到不同 `session_id`：仅在 `SessionStart` 来源明确且 provenance 仍指向当前前台 Codex 时处理允许的切换/恢复；否则视为过期/冲突，**不改现有会话、不清空、不写 resume**。
   - 对同一进程实例已判定为无效/拒绝后，不用同一进程的后续报告重新绑定，直到前台进程实例变化（参照历史 `Invalidated`/`Quarantined` 状态机思路，保护已有有效槽位）。
   - 报告序号按终端/来源单调，并与 terminal 代次/运行时实例绑定；跨 pane move、handoff、重启旧序号不得生效。
6. **冷启动与交接**：
   - 新会话的持久化记录应能区分“经前台 provenance 验证的引用”和“仅来自旧状态/无验证引用”。无验证来源的旧 Codex 引用不能自动 `codex resume`，保留 Shell 并给出不含会话内容的诊断（分类原因即可，不记录 `session_id`/transcript）。
   - 在线交接只保留仍属于同一存活终端/进程实例的 provenance；交接后若无法确认，先按未验证处理，等待新的前台验证；不要自动改写或删除历史快照字段。
   - 旧集成 v10 报告在新服务端上不得再获得 Codex 会话槽位写入权（可保持其他终端功能/状态检测）；集成版本升级后走验证路径。是否需要新方法/字段由实现决定；若需要，必须是可协商的新接口，不能让旧端静默忽略关键约束。

### 4.2 Hook 侧防误报（纵深，不替代服务端）

- 保持严格事件过滤：只处理 `SessionStart`，建议拒绝缺失/未知 `hook_event_name`（当前脚本在事件名为空时会继续）；要求非空合法 `session_id` 和非空 `transcript_path`。
- 保留 `CODEX_THREAD_ID` 非空且不等于 `session_id` 时退出；这是嵌套/继承线程抑制，不把它宣传为归属证明。
- 禁止从 cwd、其他 socket、其他 pane 环境或最近会话寻找“替代目标”；自己的环境指向哪就只报告哪或直接不报告，绝不能改发到猜测的窗格。
- 可选的自检（仅提示，不授权）：若 Hook 自身进程链明显来自 `managed app-server` 且不包含 pane 前台 Codex，则不发送 pane 级会话报告；但共享/旧 Hook 可能不遵守，所以服务端验证必须兜底。
- 不改装/不关闭用户共享服务，不要求关闭共享后台，不修改用户 Codex 正常启动命令；不对 `~/.codex` 或真实配置做测试外写入。

### 4.3 诊断与兼容

- 失败诊断只输出类别（如未验证来源、进程已替换、会话冲突、前台非 Codex、daemon 来源）以及必要且不含会话内容的进程/终端标识；不输出 `session_id`、transcript 路径/正文。
- 保留现有 `pane.report_agent_session` 对旧客户端的基本兼容边界，但 Codex 会话绑定必须由服务端 provenance 决定；旧记录不自动删除或回填。
- SSH/远端与本地使用同一服务端校验；跨服务器/共享 daemon 从另一 Herdr 会话发来的报告自然到达错误服务器并在那里因 provenance 不匹配被拒绝，不做跨端广播。

## 5. 必须补做的隔离验证（本轮未执行）

以下用于在执行阶段判定第 3 节第 D/E 项能否成为共享 daemon 的正路径；在此之前不得假设其成立：

1. 在隔离 Linux 会话中用脱敏测试会话复现：C 启动共享 managed app-server，B/C 分别运行 Codex；触发 B 的 `SessionStart`。只记录进程 PID、父进程、启动令牌、前台进程组、进程 argv（不回读对话）、Hook 输入键名及与 `session_id` 的相等性，不读取 transcript/对话内容。
2. 确认 Hook 报告进程是否属于 managed daemon/命令子进程、是否与任何前台 Codex 进程有祖先关系；确认前台 Codex 进程是否持有 transcript 文件句柄，或前台进程环境中是否真实存在当前 `CODEX_THREAD_ID` 且随切换更新（需跨平台验证）。
3. 验证显式 `codex resume <id>` 的 foreground argv 是否稳定携带目标 ID，以及能否绑定到当前 pane 前台 Codex 进程实例。
4. 回归矩阵：同目录双终端、不同目录三终端、共享服务、显式恢复、会话内切换、迟到/重复/旧进程报告、子 Agent、在线交接、冷启动保留 Shell 与单终端独立 CLI。区分真实 Codex 与模拟证据，不借用用户实际工作会话。
