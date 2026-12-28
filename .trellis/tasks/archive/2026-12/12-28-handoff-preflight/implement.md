# 实施与验证计划

1. 确认规划后再启动。按跨运行时与 API 的高风险变更处理。先核对 completed_handoff_disables_only_old_server_session_persistence、saved_machine_setup_handoffs_old_server_missing_presentation_fence、remote_live_handoff_uses_prepared_binary_identity 与冻结端点测试。隔离复现断连顺序，记录原连接和终端标识。
2. MA 统一查询契约与回滚边界。Catrice 使用 OpenCode 默认配置，拆分运行时预检、CLI 与 SSH 消费路径，避免交叉写入。由 MA 协调兼容审查。所有执行端禁止本机编译测试或操作真实服务。
3. 先补拒绝顺序、状态变化及缺字段用例，再接入只读查询、发送端检查及远程决策。检查 src/cli/server.rs、src/cli/status.rs、src/remote/attach.rs 及所有换服分支。更新 docs/next/website/src/content/docs/session-state.mdx。
4. 由 MA 按 development.md 使用可信主机变量逐条执行 ./hako remote just test-one handoff 和 ./hako remote just test-one cli::status。共享 API 改动执行 ./hako remote just check。失败定位后仅复测相关范围。
5. Linux x86_64 隔离会话验证新旧双向、两个持续连接、Shell 输入输出和 PID、拒绝后无 stop、正常单一托管成功。检查预检后状态改变，以及旧服务缺能力、查询超时与 SSH 不兼容路径。记录真实运行与模拟覆盖的区别。只清理本任务隔离资源。
6. 保留明确的人工验收说明，不拿现用会话做交接实验。回报未覆盖风险，提交前单独对齐。
