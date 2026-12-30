# 实施顺序

1. 方案确认后启动。按高风险运行时变更进行多方评审。MA 负责协议、状态机和集成。Catrice 以 OpenCode 默认配置并行分派导入映射、发送端故障路径、独立验证，按文件明确所有权。
2. 先复核 completed_handoff_disables_only_old_server_session_persistence、remote_live_handoff_uses_prepared_binary_identity 和冻结端点用例。补充混排、缺失及重复 FD、过期票据、状态变化、提交不确定等特征测试。
3. 先实现 v3 导入和恢复，核对 reattach.rs、bootstrap.rs 及 lifecycle.rs 的资源析构和超时。故障路径通过后再开放新方法及 CLI、SSH 协商。更新 docs/next 会话文档。
4. MA 在 lab-aio 的 Linux x86_64 隔离环境按改动范围执行以下检查。共享模块变更执行完整 Linux 回归，记录平台限制。

```sh
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just test-one handoff
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just check
```

5. 隔离复用 P0 三种托管组合，交错排列并覆盖多个 supervisor。双客户端持续读写，检查真实 PID、身份、输入计数、监听与 FD 生命周期。分别在首个和末个接管点注入故障。核验 0070、0071 双向兼容，区分真实 Agent 与替身验证。逐项记录 R1–R4 证据和未覆盖范围。不得操作默认服务。
