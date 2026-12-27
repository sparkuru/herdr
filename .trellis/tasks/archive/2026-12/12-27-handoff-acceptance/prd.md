# 跨平台交接与重启联合验收

执行父任务全部验收，更新未发布文档并记录限制。

## 前置条件
依赖 handoff-core、handoff-linux、handoff-windows、agent-reboot 全部完成。

## 验收
核对构建标识和主机，验证旧 SSH 调用、升级前后进程、控制权、窗口、失败恢复和正常重启。记录真实 Agent 与模拟用例的证据差异。

遵守[父任务需求与范围](../12-27-explicit-handoff-agent-recovery/prd.md)，不扩大其他子任务职责。

## 服务异常退出
两端分别记录意外终止服务后的恢复证据，与主动 handoff 和整机重启分别验收。
