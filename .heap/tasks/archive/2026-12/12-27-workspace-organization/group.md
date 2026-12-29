# M5 成组接管接口

向已运行的**目标** Session 的标准 JSON API 发送 `group.takeover.v1`，参数类型 `GroupTakeoverParams`。新会话由调用者先启动。和 agent.takeover.v1 一样，跨会话操作仅走本机 JSON socket。

- `from: String` 为源 Session 名，默认会话显式传 `"default"`。
- `expected_source_server: String` 必填。选择前读取源端 `terminal.instance.list` 返回的 `result.boot_id`，这是服务进程的启动标识。源端在协调锁内比对，系统 boot 标识另行校验。
- `require_pooled: bool` 默认 false。后台池接入必须传 true 并指定完整 terminal_id。源端预留时若已重挂则拒绝。
- 以下三个 Option<String> 恰好一个有值。整 WS 传 `source_workspace_id`（例 w1），整 Tab 传 `tab_id`（例 w1:t2），单终端传 `terminal_id`（完整 term_…，支持池成员）。
- `workspace_id: Option<String>` 为已有目标，省略或 null 即新建 WS。
- 成功返回 `ResponseResult::PaneInfo`，即目标聚焦的 `result.pane`，含 workspace_id、tab_id、pane_id、terminal_id。通过常规列表刷新其余成员。失败或超时先查询两端，禁止拆成多个单终端重试。

示例 `{"id":"move","method":"group.takeover.v1","params":{"from":"default","expected_source_server":"SOURCE_BOOT_ID","tab_id":"w1:t2","workspace_id":"w3"}}`。

## 恢复边界

- 两侧使用同一用户、同一 Herdr home 和标准 Session socket。源端按当前公开 WS 或 Tab ID 冻结成员，逐项校验完整 TerminalId、宿主代次、回调兼容性和控制冲突。独立池成员仅能按终端明确选择。旧源端找不到单终端预约会拒绝导出。
- 已有 WS 保留自身身份，按源顺序追加 Tab。新 WS 分配本会话的 ID 和 nonce。整 WS 移入新 WS 时保留自定义名和首个 Tab 根窗格的 identity_cwd。单 Tab 或终端新建 WS 使用移入根窗格的目录，不复制原 WS 名。文件浏览器 pin 和 worktree 组不复制。客户端自己的颜色和隐藏偏好需由客户端按移动结果关联。
- 全组使用同一把 home 协调锁和一份决策日志。决策日志发布前失败会释放待接管连接并恢复源端读者。ready 原子替换后即使目录同步失败仍等待协调结果。决策或布局已发布而持久化失败时，源端停止写入并保留宿主，由任一端持锁重放。部分宿主已换代时，更新源端原检查点中的对应票据，保留原布局，只移除已确认退出的成员。回滚本身先记录修复检查点，可在写入中断后继续。源服务需重新启动认领。全部换代后以目标检查点为准，认领失败需重新启动目标服务。证据冲突时保留日志并阻止相关会话继续恢复。跨系统重启仅使用持久化的布局和会话恢复信息。
- 建议主会话在隔离远端运行 `just test-one handoff_takeover`、`just test-one agent_pool`、`just test-one supervised_callback` 和 API schema、冻结端点、焦点检查。组故障点覆盖第二个 standby 失败、首次转交后源端崩溃、首次认领后目标端崩溃和两端在转交前退出的模拟重启。补测 ready、准备、确认、布局、最后一份检查点和日志删除后的目录同步失败，回滚中断，首个升代成员退出，源同名重启与池成员重挂。未在子代理中执行。
