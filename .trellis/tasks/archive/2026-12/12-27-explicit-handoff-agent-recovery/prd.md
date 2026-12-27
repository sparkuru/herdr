# 显式热切换与关机后 Agent 会话恢复

## 目标
从 Herdr 外部执行命令，让当前 Herdr 客户端和主服务退出，保留独立轻量托管进程，下一次启动再接手。正常关机后重新打开原 Agent 对话，帮助用户判断哪些工作需要跟进。

## 已有能力与限制
- src/cli/stop_all.rs 已提供 herdr server stop --all，范围为当前 Herdr home，停止会终止面板进程。src/platform/linux/shutdown.rs 监听 PrepareForShutdown。
- docs/next/website/src/content/docs/session-state.mdx 记录了单会话停止、Linux logind 关机通知、布局快照与原生 Agent 恢复。正常关机保存有时间限制，强制断电无最后一次保存保证。
- src/persist/restore.rs、src/agent_resume.rs 和 src/app/agent_resume.rs 通过会话引用或上报的恢复命令重开支持的对话。恢复依赖 Agent 自己的持久记录，不能据此推断未完成操作已成功。
- .trellis/spec/trellis-plus/architecture.md 和 src/platform/pty_supervisor/runtime.rs 说明 Linux x86_64 可选的终端托管仍使用 Herdr 可执行文件。src/terminal/runtime.rs 在创建终端时选择托管路径，默认直接管理。
- src/platform/pty_supervisor/control.rs 和 src/platform/pty_supervisor.rs 当前在未确认输出达到 1 MiB 时暂停读取 PTY。src/server/headless/reattach.rs 由服务端记录 Agent 状态，现有托管进程不持续判定 Agent 工作状态。

## 需求与验收
- 本阶段为[总路线图](../12-27-agent-lifecycle-roadmap/roadmap.md)的 M1。两平台单独验证主服务意外退出后重新接管幸存宿主，核对 PID、输出位置和一次性输入，身份不明时不得冷启动副本。
- 等待接管期间使用有界内存循环缓冲，持续读取终端输出，淘汰最旧内容，不为此将输出落盘。验收持续输出超过缓冲容量后，作业仍可推进，接手可见最新输出及明确的历史截断提示，后续输入输出正常。
- 已确认在支持托管的平台上为新建普通终端默认开启 Supervisor。build.rs 当前仅为 Linux x86_64 编译该能力。
- 已确认纳入 Windows 原生热切换，单独实施和验收。覆盖 ConPTY 保活、服务更换后原进程接管和 stop 清理。src/platform/windows.rs 可识别关机或注销状态，src/platform/mod.rs 在 Windows 上未启用主动关机监听。
- Windows 上 `herdr server handoff --all` 成功返回后，用户可直接覆盖整个原安装目录。验收时用另一兼容构建实际覆盖 herdr.exe 和完整 conpty/（含 conpty.dll 和 x64/OpenConsole.exe），期间 Agent 持续工作，新版接手后核对原 PID、输出进展和交互。不得要求用户终止宿主或重启系统。若仍有目标会话占用安装文件，不得报告已可覆盖。
- 外部命令不要求新实例已启动。检查等待期间进程清单，并验证下次接手时布局、目录和 Agent 身份。等待期间 Agent 和其他面板作业继续运行。验证原 PID、TTY、等待期间的工作进展，接手时不得重复启动 Agent。
- 已确认正常关机后恢复工作区、标签页、面板布局、目录和焦点，按现有配置恢复具备有效引用或恢复命令的 Agent 原对话。提示上次观察到仍在工作的 Agent 及所在面板，由用户决定是否继续。禁止自动发送继续指令、重放输入或工具操作。
- src/detect/mod.rs 区分 Working、Blocked、Idle 和 Unknown。src/persist/snapshot.rs 的面板快照尚未保存该状态。提示描述最后一次观测，不能据此断言任务未完成。验收覆盖空闲和未知状态不误报、无有效引用时不误开新对话。
- 正常关机后首次运行 `herdr`，恢复关机前运行的全部会话及符合条件的 Agent，前台进入 default。此前明确停止的会话不自动恢复。验收后台命名会话无需逐一进入即可恢复 Agent，避免仅启动服务。src/app/agent_resume.rs 在终端区域为零时不会产生恢复候选。

## CLI 决策（已确认）
- 公开 `herdr server handoff`，释放服务并等待下次启动接手。`--all` 沿用 `herdr server stop --all` 的会话范围。不另设 suspend，不公开 --now。
- `herdr server stop` 仍终止面板进程。handoff 不能保活时明确失败，禁止隐式转为 stop。
- `handoff --all` 在释放任何服务前预检全部目标。若任一会话未托管或无法确认可交接，整批拒绝并返回非零退出码，列出阻塞会话及原因。以两个可交接会话和一个未托管会话验收，确认全部服务、客户端连接和面板进程保持原状。
- 预检通过后若批量交接中途失败，自动尝试恢复已交接会话的服务。回滚失败时保留托管现场，逐会话报告实际状态。整批命令返回非零并明确提示暂不可覆盖升级。以第三个会话交接失败和随后回滚失败分别验收，均不得主动终止或重复启动 Agent。
- 批量交接成功后，下一次普通启动 `herdr` 自动接管该批次全部会话，前台进入 default。验收时检查 default、project-a、project-b 三个服务均可响应 API，原 Agent 进程各自只接管一次，不启动批次外原已停止的命名会话。
- 保留 `herdr server live-handoff` 原有参数和立即交接语义，兼容 src/remote/attach.rs 中的 SSH 调用。帮助和补全均不展示该入口。验收覆盖旧客户端调用新版远端的路径。

## 等待期关机
交接时记录最后观测状态和时间，轻量宿主不持续检测。若接手前关机，首次启动按保存的会话清单冷恢复。提示注明交接时间和状态可能已变化。验收使用交接时 Working、等待期间已完成的作业，不得声称关机时仍在运行。Blocked 提示此前等待输入。

## 范围以外
不承诺强制断电前最后一次保存、跨重启保留进程内存、任意旧版终端在线迁移或自动继续任务。首批平台为 Linux x86_64 和 Windows x86_64。

## 子任务与联合验收
父任务负责需求和最终审阅。各子任务按各自前置条件实施，联合验收按上述行为逐项记录。
- [交接命令和批量恢复](../12-27-handoff-core/prd.md) — 无前置子任务。
- [Linux 默认托管和延迟接管](../12-27-handoff-linux/prd.md) — 依赖 handoff-core 的宿主契约。
- [Windows ConPTY 托管与整目录覆盖](../12-27-handoff-windows/prd.md) — 依赖 handoff-core 的宿主契约。
- [关机后恢复会话与工作提示](../12-27-agent-reboot/prd.md) — 依赖 handoff-core 的会话清单。等待期间关机验收依赖两个平台宿主。
- [跨平台交接与重启联合验收](../12-27-handoff-acceptance/prd.md) — 依赖 handoff-core、handoff-linux、handoff-windows、agent-reboot 全部完成。
