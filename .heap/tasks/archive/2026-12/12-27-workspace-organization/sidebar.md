# 桌面侧栏接口

单一任务内的客户端模块为 `src/client/shell/sections.rs` 与 `sections/`。不改快照、命名编解码器、终端归属或手机布局。

## 手势

侧栏不足 9 行时使用 S、A、B 三个入口切换空间、Agent 和后台，三者保留各自的折叠偏好。高度不足以显示列表时仍保留标题。普通高度的 Agent 标题右侧 ⇅ 单独切换排序。

- `sections::{SPACES, AGENTS, BACKGROUND}` 为三个分区的数组索引。主标题用 `hits.sections.headings[i]`。隐藏标题用 `hits.sections.hidden[i]`，只接受前两个索引。`lists[i]` 是隐藏列表或后台列表，`rows` 是二者的可见行和 Item。普通行仍使用 `hits.workspaces`、`agents`、`endpoint_agents`。后台刷新按钮为 `hits.sections.refresh`。
- `sidebar_item_at(point)` 取按下时的 Item。也可调用 `sidebar_item(&endpoint, section, id)` 生成普通行身份。`Item` 保存 endpoint、section、完整 id、hidden、boot 和 generation。执行前必须再用 `sidebar_item_current(&item)` 核对。服务动作另查在线、活动端点、方法及目标身份。
- `press_sidebar_item` 捕获源。`sidebar_gesture` 优先处理隐藏、恢复和取消，普通 WS 重排仍交给 mouse.rs。拖回同分区标题或正文即恢复。只在拖动与释放命中同一目标时提交。Agent 单击在释放时聚焦。移动模块使用 `sidebar_drop_target` 与 `finish_sidebar_move`，保留 `Press.movement` 和隐藏高亮 `Press.over` 的互斥。菜单模块可以通过 `bind_sidebar_menu(point)` 接管 Sidebar 和 Pool，并需保留 Hide、Unhide、UnhideAll 的派发。
- `set_sidebar_hidden(&item, hide, outcome)` 验证身份、保存偏好并处理焦点。`unhide_all(section, outcome)` 只清除当前客户端登记的各端点的对应分区。隐藏 WS 临时遮住其 Agent，保留每个 Agent 独立的隐藏选择。当前 WS 隐藏后先选本端点最近使用的未隐藏 WS，再按距离选邻项。无可选项时保留终端。
- `sections.prefs.hidden(&endpoint, SPACES | AGENTS, id)` 读取显式隐藏，`visible_agent(&endpoint, ws_id, pane_id)` 读取实际可见性。迁移成功、已知新旧身份后可用 `prefs.set_hidden(&endpoint, section, id, bool)` 批量更新，再调用 `persist_chrome_preferences(outcome)`。跨会话目标需使用目标会话自己的偏好路径，不可只凭相同短 ID 继承。移动失败不改。

## 后台

- `sections.pool: Vec<PoolMember>` 只缓存活动端点，按完整 terminal_id 查询。名称与来源取 agent、origin_workspace、origin_tab，详情可读 cwd、status_source、observed_at_ms。短 ID 仅用于展示。
- `sections.refresh = true` 标记失效。客户端定时器通过 `request_sidebar_pool(outcome)` 消费标记，仅对广告 agent.pool.v1 的可见展开列表请求一次，单请求在途。首次、重新展开、连接替换、Pane 数量变化和相关写操作成功触发刷新。手动点击 ↻ 也可刷新。没有定时轮询，其他会话产生的纯状态变化可能需手动刷新。
- 背景菜单和移动由其他代理接入。此处未运行任何验证。请主会话在远端检查 sidebar_sections、agent_sort_toggle、workspace_navigation、space_colors、endpoints、chrome_context、agent_pool、端点冻结及渲染缩放。
