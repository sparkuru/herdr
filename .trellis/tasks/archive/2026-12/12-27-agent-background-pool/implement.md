# M3 实施顺序

依赖：M1、M2。

1. 对照 src/app/actions.rs、src/app/runtime.rs、src/persist/snapshot.rs、src/server/headless/reattach.rs 及现有测试，按[总计划](../12-27-agent-lifecycle-roadmap/implement.md)核对风险和前置证据。
2. 将后台归属记录在运行时，不创建隐藏的占位面板。逐项审计最后一个面板关闭、空布局保存、退出回收和 stop。客户端显示状态来源及最后观测时间。
3. 最后一个面板转后台后 PID 不变，关闭原工作区后任务仍推进。热切换与服务崩溃后无孤儿，正常关机后不重复恢复。显式结束仅影响所选实例。
4. 主会话按总计划远端运行相关检查，初始过滤词为 close_workspace，按实际新增测试名补齐。记录未覆盖项和失败时的归属状态。

## 实施前审查
life1227-poolreview 与主会话复核。M1/M2 已有运行时接口，Linux 通过，Windows 回放修复在独立快照复验，保留联合验收门槛。用户明确确认删除工作区仅保留事先放入池中的 Agent。先保护 close_workspace、api_pane_move、terminal_recovery_keeps_detached_host_and_dormant_pane_distinct，再覆盖池中最后一个终端、无布局恢复及退出。共享行为经能力协商。旧 pane ID 和事件来源必须区分，控制权凭据不可暴露。
