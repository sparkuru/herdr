# 关机后恢复会话与工作提示

依赖 handoff-core 的会话清单。等待期间关机验收依赖两个平台宿主。

1. 阅读[执行计划](../12-27-explicit-handoff-agent-recovery/implement.md)与完整架构规范，核对 src/persist/snapshot.rs、src/app/agent_resume.rs、src/platform/linux/shutdown.rs、src/platform/windows.rs 及现有行为。
2. 正常关机后恢复活跃会话和有效对话，按最后已知状态提示。 按父计划对应阶段实施，保留兼容入口与失败恢复路径。
3. 验证旧快照、缺失引用、恢复禁用、后台无客户端和重复启动。分别在运行与等待期关机，核对提示时间和未重放操作。
4. 由主会话按父计划的远端命令执行对应检查，相关过滤词为 session_restore agent_resume。验证实际命中并记录平台、覆盖和限制。
