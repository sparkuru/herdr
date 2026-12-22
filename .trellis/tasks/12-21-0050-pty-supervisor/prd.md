# 0050.04 独立 PTY Supervisor

[父任务](../12-21-workspace-transfer-continuity/prd.md) · 前置子任务编号为 01。

## 目标

在 Linux x86_64 实现独立 PTY 持有与受控接管。定义权限、单一读写者、断开期间输出处理、子进程回收和显式停止。

## 验收

隔离中强制结束 Server 后原子进程仍运行。拒绝并发接管和过期所有者，验证输出背压、正常退出及无孤儿进程，记录资源开销。

遵循父任务的[设计约束](../12-21-workspace-transfer-continuity/design.md)和[联合验证计划](../12-21-workspace-transfer-continuity/implement.md)。完成时记录构建来源、操作、观察结果和未测范围。
