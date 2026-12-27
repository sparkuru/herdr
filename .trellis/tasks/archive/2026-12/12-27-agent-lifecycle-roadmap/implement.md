# 路线图执行计划

按 [M1 至 M6](roadmap.md) 的依赖推进，父任务仅做集成审阅。各任务实施前核对产品决策、完整架构规范、上一阶段证据和本阶段风险。改动共享身份、持久化或交接前进行 roundtable 并命名已有行为测试，保留已发布端点契约。

- M1 在现有五个子任务内补齐原服务异常退出恢复，避免以主动交接代替崩溃验收。
- M2 以对抗性身份状态和双重认领验证。M3 先验证最后一个面板关闭，M4 再验证直接移动和从池中挂载。M5 先验证源退出后的 Agent 集成回调，再验证异常恢复。
- M6 在两端记录构建、进程与交互证据，逐项对照路线图。明确未验证内容，未完成的阶段不归档。

由主会话在授权远端执行对应检查，分阶段选用。过滤器须核对命中，新增场景使用真实测试名。共享模块变动后运行项目完整检查。Windows 和重启实验限定在隔离来宾，参照 M1 执行计划。
```sh
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just test-one terminal
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just test-one close_workspace
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just test-one api_pane_move
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just test-one handoff
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just check
```
