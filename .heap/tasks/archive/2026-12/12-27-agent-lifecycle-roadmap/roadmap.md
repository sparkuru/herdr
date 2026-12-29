# Agent 生命周期路线图

终点是同一台机器上的跨 Session 接管。先保证换服务不丢作业，再让 Agent 离开面板，最终让另一会话接手原进程。M1 至 M6 已完成，详见[验收索引](verification.md)。

| 里程碑 | 任务 | 前置条件 | 交付结果 |
|---|---|---|---|
| M1 | [热切换、崩溃与关机恢复](../12-27-explicit-handoff-agent-recovery/prd.md) | 沿用已有五个子任务 | 服务主动释放或意外退出后可重连幸存宿主。正常关机后按记录恢复对话。 |
| M2 | [终端身份、宿主登记与控制权](../12-27-terminal-ownership/prd.md) | M1 的 handoff-core 定义契约时一并审查身份字段。完整验收在 M1 通过后进行。 | 终端不依赖可见面板存活。可查询当前用户的活跃宿主、所属会话和绑定状态，区分在线、等待接管、失联及仅有快照。 |
| M3 | [后台 Agent 池与重新挂载](../12-27-agent-background-pool/prd.md) | M1、M2。 | 允许显式将运行中的 Agent 留在后台，列出、选回或明确结束。关闭原 Workspace 后保留已放入池中的 Agent。 |
| M4 | [跨 Workspace 移动与后台挂载](../12-27-agent-workspace-attach/prd.md) | M3。 | 复用已有 pane move，将后台 Agent 挂到同 Session 的其他 Workspace，并保持原有直接移动能力。 |
| M5 | [同机跨 Session 接管](../12-27-agent-session-takeover/prd.md) | M2、M3、M4。 | 同一主机、用户和 Herdr home 内，目标 Session 接管另一 Session 的活动终端，源服务随后可退出。 |
| M6 | [Agent 生命周期端到端验收](../12-27-agent-lifecycle-acceptance/prd.md) | M1 至 M5 全部完成。 | 在 Linux 和 Windows 上验证整条路径，发布验收记录及未发布版本的使用说明。 |

## M1 内部顺序
[交接契约](../12-27-handoff-core/prd.md) → [Linux](../12-27-handoff-linux/prd.md) 与 [Windows](../12-27-handoff-windows/prd.md) → [重启恢复](../12-27-agent-reboot/prd.md) → [平台联合验收](../12-27-handoff-acceptance/prd.md)。M2 的身份约束从交接契约阶段开始审查，避免将“每个终端必有面板”写死在新协议中。

## 终点验收
在 Linux x86_64 和 Windows x86_64 分别运行以下场景。

1. Session A 的 Workspace 1 启动 Agent，记录终端身份、PID、作业进度。更换服务并模拟服务崩溃，核实原进程继续推进。
2. Agent 转后台，关闭原 Workspace，重新挂载到 Workspace 2。验证状态、输出、输入和焦点。
3. Session B 接手，停止 A。验证 B 仍独占控制权，集成回调归属正确。重启 A 后没有第二份 Agent。
4. 在 B 再次热切换，然后正常重启实验系统。仅 B 恢复对应对话，不自动续发任务。冷恢复以对话身份为准。
5. 注入目标消失、并发认领、确认丢失、宿主失联、权限与版本不匹配。检查无误投、双写、静默终止或重复恢复。

## 范围
按同机、同用户、同 Herdr home 规划。跨 Workspace 指一个 Session 内，跨 Session 指不同服务之间。支持受托管的普通终端，优先验证 Agent。沿用现有 CLI、API 和 TUI 交互，具体新命令名称在各阶段设计时确定。

不延伸到跨机器进程迁移、多客户端新产品、自动执行未完成指令或通用进程内存快照。仅显式放入后台池的 Agent 在删除原 Workspace 后继续运行。
