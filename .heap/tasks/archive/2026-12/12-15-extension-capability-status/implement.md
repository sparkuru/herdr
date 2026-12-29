# 实施与验证

1. 复核 src/cli/status.rs 的本地、SSH、JSON 和错误路径，追踪高亮与图片展示依据。以 tests/machine_setup.rs 中 remote_status_is_read_only_and_uses_the_requested_session 保护目标会话和无副作用行为。
2. 增加能力分组、状态与原因映射，注册 workspace。覆盖四种状态、缺工具、服务停止、旧端缺字段、远程图片限制及未知客户端能力。
3. 接入文本树和增量 JSON。更新旧文本断言，保留兼容字段断言。核验无颜色输出、树形缩进和无插件占位。同步 docs/next 中英文 CLI 文档。
4. 在 lab-aio 的隔离 Linux x86_64 工作区运行 just test-one status，按变更范围检查格式和 git diff --check。使用新版原生 herdr status 和 herdr --remote lab-aio status 验收终端、管道和 --json，核对查询前后服务状态，无需启动服务。记录未验证组合。

## 2026-12-15 验收

本地与 SSH 的 status 和 --json 保持只读。已验证停止、旧版、正常、缺工具及无 ANSI 输出。status_tree_separates_client_limits_from_target_reports 与 remote_status_is_read_only_and_uses_the_requested_session 覆盖旧字段、退出语义及客户端限制。未启动插件或安装工具。
