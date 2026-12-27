# 跨 Workspace 移动与后台挂载

## 设计边界
src/app/api/panes.rs、src/workspace/tab.rs、src/app/actions.rs。

有面板时沿用现有移动路径。无面板时先验证目标并预留位置，成功后再发布绑定。沿用原有别名和焦点约定，处理源工作区消失。

遵守[共用契约](../12-27-agent-lifecycle-roadmap/design.md)。控制权不明时禁止新建替代进程。只在持有者确认后发布归属变化，客户端展示与运行时状态分开。
