# 后台 Agent 池与重新挂载

## 设计边界
src/app/actions.rs、src/app/runtime.rs、src/persist/snapshot.rs、src/server/headless/reattach.rs。

将后台归属记录在运行时，不创建隐藏的占位面板。逐项审计最后一个面板关闭、空布局保存、退出回收和 stop。客户端显示状态来源及最后观测时间。

遵守[共用契约](../12-27-agent-lifecycle-roadmap/design.md)。控制权不明时禁止新建替代进程。只在持有者确认后发布归属变化，客户端展示与运行时状态分开。
