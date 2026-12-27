# 现有身份与移动行为

- src/terminal/id.rs 声明 TerminalId 不可从布局派生，当前时间加进程内计数器分配。跨服务时核查碰撞和导入语义，不以公开 ID 授权。
- src/app/actions.rs 的 close_pane_removes_unattached_terminal_state、close_tab_removes_unattached_terminal_states 和 close_workspace_removes_unattached_terminal_states 保护关闭后回收。后台保留必须显式建模，避免误删和泄漏。
- src/app/api/panes.rs 的 handle_pane_move、recover_failed_pane_move 与 api_pane_move_* 已覆盖跨工作区和回滚。docs/next/website/src/content/docs/cli-reference.mdx 的 pane move 记录旧标识别名。agent-automation.mdx 说明已有等待会结束，不承诺透明转移订阅。
- src/pane.rs 在创建时写入工作区、标签页及面板环境。进程迁移后旧环境无法原地更新。跨服务先验证回调、旧 socket 与标识复用，不能依赖源服务永驻。
- src/server/headless/reattach.rs 当前要求面板映射完整，后台池必须另行表达无面板终端。完整阅读 architecture.md 的 Supervised Linux terminals 和 Agent 状态章节，注入可能截断。
