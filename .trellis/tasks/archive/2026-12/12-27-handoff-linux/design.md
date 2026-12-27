# Linux 默认托管和延迟接管

依赖 handoff-core 的宿主契约。 采用[共用设计](../12-27-explicit-handoff-agent-recovery/design.md)中本阶段的契约和失败处理。

重点边界为 src/platform/pty_supervisor.rs、src/terminal/runtime.rs。Linux x86_64 默认托管新普通终端，确保等待期间持续执行和有界输出。

验证 PID、TTY、变量、窗口大小和输入仅一次。超出缓冲后继续输出，检查截断提示。保留在线确认与异常恢复保护。
