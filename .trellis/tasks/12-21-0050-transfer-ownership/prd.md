# 0050.02 跨 Workspace 传输与授权

[父任务](../12-21-workspace-transfer-continuity/prd.md) · 前置子任务编号为 01。

## 目标

拆分浏览器与连接级串行调度。将批次、进度和历史绑定原来源，逐项校验批次授权。

## 验收

执行父 PRD 的 P1 全部场景。切到 B 后第二个文件仍能开始，B 不能借用授权。覆盖取消、迟到响应、旧端降级和结果未知。

遵循父任务的[设计约束](../12-21-workspace-transfer-continuity/design.md)和[联合验证计划](../12-21-workspace-transfer-continuity/implement.md)。完成时记录构建来源、操作、观察结果和未测范围。
