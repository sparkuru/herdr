# 跨平台交接与重启联合验收

依赖 handoff-core、handoff-linux、handoff-windows、agent-reboot 全部完成。 采用[共用设计](../12-27-explicit-handoff-agent-recovery/design.md)中本阶段的契约和失败处理。

重点边界为 scripts/server-lab/README.md、docs/next/website/src/content/docs/session-state.mdx。执行父任务全部验收，更新未发布文档并记录限制。

核对构建标识和主机，验证旧 SSH 调用、升级前后进程、控制权、窗口、失败恢复和正常重启。记录真实 Agent 与模拟用例的证据差异。
