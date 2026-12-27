# M4 实施顺序

依赖：M3。

1. 对照 src/app/api/panes.rs、src/workspace/tab.rs、src/app/actions.rs 及现有测试，按[总计划](../12-27-agent-lifecycle-roadmap/implement.md)核对风险和前置证据。
2. 有面板时沿用现有移动路径。无面板时先验证目标并预留位置，成功后再发布绑定。沿用原有别名和焦点约定，处理源工作区消失。
3. A 转后台后关闭 A，再挂到 B。进程和 TerminalId 不变，旧别名无串线，输入仅一次。目标消失时仍可从池中取回。既有 pane move 行为保持。
4. 主会话按总计划远端运行相关检查，初始过滤词为 api_pane_move，按实际新增测试名补齐。记录未覆盖项和失败时的归属状态。
