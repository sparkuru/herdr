# 跨平台交接与重启联合验收

依赖 handoff-core、handoff-linux、handoff-windows、agent-reboot 全部完成。

1. 阅读[执行计划](../12-27-explicit-handoff-agent-recovery/implement.md)与完整架构规范，核对 scripts/server-lab/README.md、docs/next/website/src/content/docs/session-state.mdx 及现有行为。
2. 执行父任务全部验收，更新未发布文档并记录限制。 按父计划对应阶段实施，保留兼容入口与失败恢复路径。
3. 核对构建标识和主机，验证旧 SSH 调用、升级前后进程、控制权、窗口、失败恢复和正常重启。记录真实 Agent 与模拟用例的证据差异。
4. 由主会话按父计划的远端命令执行对应检查，相关过滤词为 handoff。验证实际命中并记录平台、覆盖和限制。
