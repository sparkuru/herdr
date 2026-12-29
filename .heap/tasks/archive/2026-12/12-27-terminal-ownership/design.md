# 终端身份、宿主登记与控制权

## 设计边界
src/terminal/id.rs、src/terminal/state.rs、src/app/state.rs、src/server/headless/reattach.rs。

复用 TerminalId，核查跨进程分配碰撞。将逻辑身份、活实例代次、可选面板绑定和控制权凭据分离。提供只读发现与能力协商，私有票据不出现在列表里。

遵守[共用契约](../12-27-agent-lifecycle-roadmap/design.md)。控制权不明时禁止新建替代进程。只在持有者确认后发布归属变化，客户端展示与运行时状态分开。
