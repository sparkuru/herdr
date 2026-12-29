# M5 实施顺序

依赖：M2、M3、M4。

1. 对照 src/session.rs、src/pane.rs、src/server/handoff.rs、src/app/api/panes.rs、src/agent_resume.rs 及现有测试，按[总计划](../12-27-agent-lifecycle-roadmap/implement.md)核对风险和前置证据。
2. 验证源和目标能力及身份，准备目标布局，冻结源写入，由宿主切换唯一控制权。按实际持有者核对结果，更新源和目标的恢复记录。验证启动时的环境、集成回调及旧地址在源服务退出后的路由，无法安全定位则拒绝误投。
3. default 与命名 Session 双向接管及两命名会话互转。源退出后目标仍能交互、接收 Agent 状态，源重启不复活副本。目标崩溃、并发认领、断连和确认丢失均无双写，失败可定位并恢复。
4. 主会话按总计划远端运行相关检查，初始过滤词为 handoff，按实际新增测试名补齐。记录未覆盖项和失败时的归属状态。

## 圆桌与保护行为
life1227-poolreview 识别原始 socket 目录、丢失提交回执、旧环境误投和直接 attach 绕过。保持旧 live_handoff_accepts_canonical_pane_id_from_child_env、api_pane_move、agent_pool 和 stale_generation 行为。ACjm1nh8 加两处编译修复，初步检查 30/30，最终工作树待重验。life1227-route 处理回调，life1227-takeover 负责协调与恢复，life1227-transfer 负责宿主接口。Windows M1 独立复验中。未经联合验收不归档。
