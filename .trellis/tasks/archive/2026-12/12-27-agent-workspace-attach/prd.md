# M4 · 跨 Workspace 移动与后台挂载

复用已有 pane move，将后台 Agent 挂到同 Session 的其他 Workspace，并保持原有直接移动能力。

## 依赖
M3。

## 验收
A 转后台后关闭 A，再挂到 B。进程和 TerminalId 不变，旧别名无串线，输入仅一次。目标消失时仍可从池中取回。既有 pane move 行为保持。

平台、非目标与跨阶段约束见[总路线图](../12-27-agent-lifecycle-roadmap/roadmap.md)。本任务不改变已发布协议的语义。
