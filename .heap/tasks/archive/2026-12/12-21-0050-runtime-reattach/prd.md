# 0050.05 Live Handoff 与崩溃重连

[父任务](../12-21-workspace-transfer-continuity/prd.md) · 前置子任务编号为 04。

## 目标

衔接现有 Unix 交接和 Supervisor，恢复终端映射、输入、尺寸、画面与客户端订阅。区分主动停服和意外退出。

## 验收

对照 01 验证提交前回滚、提交后确认丢失、Server 崩溃重连。核对原 PID、Shell 变量、连续输出及单次输入，旧客户端仍能协商。

遵循父任务的[设计约束](../12-21-workspace-transfer-continuity/design.md)和[联合验证计划](../12-21-workspace-transfer-continuity/implement.md)。完成时记录构建来源、操作、观察结果和未测范围。
