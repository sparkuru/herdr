# 0050.01 复现与生命周期基线

[父任务](../12-21-workspace-transfer-continuity/prd.md) · 前置子任务编号为 无。

## 目标

复现 0045 的 A→B→A，追踪客户端重置、服务端授权与文件落盘。在隔离会话记录现有 Unix Live Handoff 成功、提交前失败和断线行为。

## 验收

记录两端构建、连接代次、任务与 PTY 身份、子进程 PID、摘要和失败点。区分实测与推断。先做跨模块风险评审，列出保护行为和特征测试。

遵循父任务的[设计约束](../12-21-workspace-transfer-continuity/design.md)和[联合验证计划](../12-21-workspace-transfer-continuity/implement.md)。完成时记录构建来源、操作、观察结果和未测范围。
