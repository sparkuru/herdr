# 关机后恢复会话与工作提示

依赖 handoff-core 的会话清单。等待期间关机验收依赖两个平台宿主。 采用[共用设计](../12-27-explicit-handoff-agent-recovery/design.md)中本阶段的契约和失败处理。

重点边界为 src/persist/snapshot.rs、src/app/agent_resume.rs、src/platform/linux/shutdown.rs、src/platform/windows.rs。正常关机后恢复活跃会话和有效对话，按最后已知状态提示。

验证旧快照、缺失引用、恢复禁用、后台无客户端和重复启动。分别在运行与等待期关机，核对提示时间和未重放操作。
