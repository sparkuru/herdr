# M5 · 同机跨 Session 接管

同一主机、用户和 Herdr home 内，目标 Session 接管另一 Session 的活动终端，源服务随后可退出。

## 依赖
M2、M3、M4。

## 验收
default 与命名 Session 双向接管及两命名会话互转。源退出后目标仍能交互、接收 Agent 状态，源重启不复活副本。目标崩溃、并发认领、断连和确认丢失均无双写，失败可定位并恢复。

平台、非目标与跨阶段约束见[总路线图](../12-27-agent-lifecycle-roadmap/roadmap.md)。本任务不改变已发布协议的语义。
