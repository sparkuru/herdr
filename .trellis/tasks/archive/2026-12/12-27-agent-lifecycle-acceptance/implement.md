# M6 实施顺序

依赖：M1 至 M5 全部完成。

1. 对照 scripts/server-lab/README.md、docs/next/website/src/content/docs/、tests/pty_supervisor.rs、tests/live_handoff.rs 及现有测试，按[总计划](../12-27-agent-lifecycle-roadmap/implement.md)核对风险和前置证据。
2. 用隔离来宾记录构建、终端身份、进程、控制者、输入序号及对话引用。分别验证原进程连续和新进程恢复，记录不支持的组合。
3. 完成路线图端到端场景和故障矩阵。分开列出真实 Agent、模拟测试、旧客户端和平台限制。缺少原生证据的检查不得标为通过。
4. 主会话按总计划远端运行相关检查，初始过滤词为 handoff，按实际新增测试名补齐。记录未覆盖项和失败时的归属状态。
