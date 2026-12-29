# 交接命令和批量恢复

无前置子任务。 采用[共用设计](../12-27-explicit-handoff-agent-recovery/design.md)中本阶段的契约和失败处理。

重点边界为 src/cli/stop_all.rs、src/server/handoff.rs。实现公开命令、旧版兼容、预检、回滚及批量接管。

先用模拟宿主验证未托管拒绝、第三个会话失败、回滚失败和并发接管。再验证帮助、补全、旧 SSH 参数以及 stop 在等待期的清理。
