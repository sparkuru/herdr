# 后台池

life1227-poolreview、pool、poolrestore、audit。主会话在 hack4fun 上首轮 nextest 69da2b8f 中验证 agent_pool_last_pane_survives_handoff_and_crash_with_one_input_owner、agent_pool_workspace_close_retry_and_selective_termination 以及 supervised_callback_survives_pool_handoff_and_reattach。关闭 Workspace 只保留明确进入后台的 A，留在面板中的 B 随之停止。支持单独终止指定后台终端。审查追加宿主确认和恢复别名去重，复测见[联合验收](../12-27-agent-lifecycle-acceptance/verification.md)。
