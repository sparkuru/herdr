# 交接命令和批量恢复

无前置子任务。

1. 阅读[执行计划](../12-27-explicit-handoff-agent-recovery/implement.md)与完整架构规范，核对 src/cli/stop_all.rs、src/server/handoff.rs 及现有行为。
2. 实现公开命令、旧版兼容、预检、回滚及批量接管。 按父计划对应阶段实施，保留兼容入口与失败恢复路径。
3. 先用模拟宿主验证未托管拒绝、第三个会话失败、回滚失败和并发接管。再验证帮助、补全、旧 SSH 参数以及 stop 在等待期的清理。
4. 由主会话按父计划的远端命令执行对应检查，相关过滤词为 lifecycle_stop live_handoff。验证实际命中并记录平台、覆盖和限制。

## 实施前审查
catrice life1227-review 和主会话确认属于共享运行时高风险改动。保护 live_handoff_preserves_pane_process_io、live_handoff_after_restored_failure_rolls_back_old_server 和 lifecycle_stop。life1227-core 负责服务与 CLI 批次事务。旧交接在检查前断开客户端，新路径须先预留，清单私有，控制权不明时拒绝冷启动。life1227-linux 负责托管等待和有界输出。life1227-builder 为远端隔离工作区增加可选根路径。保留旧 SSH 与冻结端点。
