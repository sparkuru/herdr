# Agent 生命周期端到端验收

## 设计边界
scripts/server-lab/README.md、docs/next/website/src/content/docs/、tests/pty_supervisor.rs、tests/live_handoff.rs。

用隔离来宾记录构建、终端身份、进程、控制者、输入序号及对话引用。分别验证原进程连续和新进程恢复，记录不支持的组合。

遵守[共用契约](../12-27-agent-lifecycle-roadmap/design.md)。控制权不明时禁止新建替代进程。只在持有者确认后发布归属变化，客户端展示与运行时状态分开。
