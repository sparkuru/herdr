# Linux 默认托管和延迟接管

依赖 handoff-core 的宿主契约。

1. 阅读[执行计划](../12-27-explicit-handoff-agent-recovery/implement.md)与完整架构规范，核对 src/platform/pty_supervisor.rs、src/terminal/runtime.rs 及现有行为。
2. Linux x86_64 默认托管新普通终端，确保等待期间持续执行和有界输出。 按父计划对应阶段实施，保留兼容入口与失败恢复路径。
3. 验证 PID、TTY、变量、窗口大小和输入仅一次。超出缓冲后继续输出，检查截断提示。保留在线确认与异常恢复保护。
4. 由主会话按父计划的远端命令执行对应检查，相关过滤词为 pty_supervisor live_handoff。验证实际命中并记录平台、覆盖和限制。
