# 验证顺序
- [x] Catrice herdr1226-baseline 编写复现，MA 在隔离 lab-aio 环境执行。保护 remote_workspace_transfer_background_download_survives_hide_until_root_changes 和 remote_workspace_transfer_expired_and_unknown_results_do_not_replay。
- [x] 分别记录 A→B→A、提交前失败、主动交接与断线，比较 tests/live_handoff.rs 和实际 PID、输入、输出。只回收专属资源。
- [x] 核实原始失败证据后启动 02、03、04。测试夹具独立撤回。
