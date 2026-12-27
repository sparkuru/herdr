# 同机跨 Session 接管

## 设计边界
src/session.rs、src/pane.rs、src/server/handoff.rs、src/app/api/panes.rs、src/agent_resume.rs。

验证源和目标能力及身份，准备目标布局，冻结源写入，由宿主切换唯一控制权。按实际持有者核对结果，更新源和目标的恢复记录。验证启动时的环境、集成回调及旧地址在源服务退出后的路由，无法安全定位则拒绝误投。

遵守[共用契约](../12-27-agent-lifecycle-roadmap/design.md)。控制权不明时禁止新建替代进程。只在持有者确认后发布归属变化，客户端展示与运行时状态分开。
