# 身份核对设计

## 故障边界

- Codex 集成 v10 的 src/integration/assets/codex/herdr-agent-state.sh:34、57–80 组合环境中的窗格和 socket 与 SessionStart 会话 ID。继承线程 ID 检查不能单独证明终端归属。先隔离复现共享后台与前台环境不同的情况，区分事件来源错误和服务端路由错误。
- Claude Code v11 的 src/integration/assets/claude/herdr-agent-state.sh:51–82 排除子 Agent，仍从环境取路由。OpenCode v13 的 src/integration/assets/opencode/herdr-agent-state.js:62、109、158 和 herdr-tui-session.js:14、26、108 分别涉及后台、TUI 和父会话归属。检查无界面后台与多个 TUI 的冲突，避免后台事件抢占前台选择。
- src/app/api/panes.rs:1602 解析事件来源并处理序号和会话。沿 src/platform/pty_supervisor/callback.rs:41 的租约检查核对终端、控制者及代际。src/persist/restore.rs:715–728 无有效引用会回落到 Shell。src/agent_resume.rs:205–252 按 Agent 生成恢复参数。

## 决策

保留服务端为归属权威。优先复用真实终端启动关联、现有回调及有效租约，核查独立的前台会话证据。错误继承可能同时污染 pane、terminal 和 socket，单纯比较这三个字段不足以判定归属。共享后台没有可信关联时，优先从原生前台通道补证；证据冲突时拒绝写入并给出不含会话内容的诊断。禁止用 cwd、窗口焦点、最新时间、进程名或最后一条会话作为归属依据。

仅在确认需要时扩展可协商的接口，旧端不能静默忽略关键约束。保持冻结协议、旧快照和单一终端流程。历史错误数据不自动改写，无法确认时不自动续接。区分阻止错绑与成功恢复，不能只靠拒绝所有报告通过验收。

## Linux 方案与依据

核对 Codex CLI 0.180.0 对应的 [前台报告](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/tui/src/app/terminal_resume.rs)、[启动条件](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/tui/src/startup_orchestration.rs) 和 [SessionStart 输入](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/hooks/src/schema.rs)。SessionStart 的输入没有前台终端标识。Linux Hook v11 忽略 managed daemon 和脱离控制终端的 Codex app-server 祖先进程。不能把共享服务继承的环境当成前台凭证。

新建 Linux PTY 获得独立 OSC7577_TOKEN。复用 OSC 流解析器分帧，在终端锁外只对完整有界的 7577 报告校验。使用窗格 Shell 的令牌、前台进程组、会话、控制终端、可执行文件及报告时效核对，只接受原生 Codex resume UUID 或显式撤销。原始 argv 和 cwd 不进入恢复计划。身份属于运行时，沿现有终端引用持久化，不改冻结协议，不记录令牌。终端接收报告和检测 Agent 生命周期各自独立。

Codex 主动禁用上报的情况包括非默认 CODEX_HOME、SSH、复用器、部分命令行覆盖项和不安全的安装位置。未保存对话也没有可用报告。保留独立 Hook 和既有显式启动路径。在线交接不会给已经运行的旧 Shell 注入新变量。历史快照没有可供核验的证据，不能自动补证。区分旧版本集成、旧 Shell 与支持该能力的新终端。
