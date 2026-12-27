# Windows ConPTY 托管与整目录覆盖

依赖 handoff-core 的宿主契约。

1. 阅读[执行计划](../12-27-explicit-handoff-agent-recovery/implement.md)与完整架构规范，核对 src/platform/windows.rs、scripts/release_full.py 及现有行为。
2. 实现 Windows x86_64 用户级托管及原安装目录释放。 按父计划对应阶段实施，保留兼容入口与失败恢复路径。
3. 先验证脱离启动进程及宿主文件来源，再验证同用户管道与单控制者。两份兼容包实际覆盖整目录，核对原 PID、输出、输入、stop 和旧副本清理。
4. 由主会话按父计划的远端命令执行对应检查，相关过滤词为 handoff。验证实际命中并记录平台、覆盖和限制。
