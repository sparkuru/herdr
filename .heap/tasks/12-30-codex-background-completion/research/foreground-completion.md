# 0071 观察与代码对照

2026-12-30，本机默认正式服务 0071，用户指出 27gl。只读检查 w7:p1 的 detection 底部 text、ansi、agent explain --json 及 agent list，不留正文、身份、草稿和原始屏幕。首次观察有一个后台终端提示、已有草稿，匹配 osc_title_idle，idle 且无 completion_seq。其后自然发生下一轮。
- 16:07:28 后台行存在，osc_title_working，working，state_change_seq 922。
- 16:07:37、16:07:42、16:08:08 后台行存在，osc_title_idle，idle，state_change_seq 928，completion_seq 缺失。均为 focused=false，不等同于未呈现。
- 序号为服务全局递增。采样非原子，不能推断中间状态、记录是否曾生成、会话是否始终同一或后台行导致问题。未在最新构建复现。
- 只读 catrice ask42-state（检测、Hook、服务端）与 ask42-view（客户端投影）均为 Codex gpt-6.1-terra max。子进程未获主会话 Heap 绑定，仅作为静态参考，MA 已复核绑定与下列路径。
- src/detect/manifests/codex.toml 的标题规则分别判工作与空闲。src/pane/agent_detection.rs 中 visible_idle 不走普通空闲延迟。Codex Hook 只处理 SessionStart。src/app/actions.rs 的 update_terminal_state 和 is_completion_transition、src/terminal/state.rs 的 finish_agent_process_acquisition 控制生成或抑制，身份改变可能清除完成。src/app/agents.rs 输出序号。0071 与工作树应分别复验，身份保护已变更。
- src/client/shell/endpoint_agent_state.rs 校验匹配的完成与快照，acknowledge_surface 按帧确认已读，不会清掉服务端完成序号。src/client/shell/agent_sidebar.rs 的问询指示独立。查看时空心圆可能正常。
