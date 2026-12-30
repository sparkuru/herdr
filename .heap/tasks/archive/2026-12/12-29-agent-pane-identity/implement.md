# 实施顺序

1. 方案确认后再启动。按跨运行时、身份和持久化的高风险任务处理，先评审已有 agent-session、回调、takeover 和 session_restore 测试。MA 负责共享边界与独立验收，Catrice 使用 OpenCode 默认配置并行分派三种集成和隔离验证，保留其他工作。
2. 在 lab-aio 的隔离快照做修复前对照，构造 A 启动后台、B/C 发起及续接对话、同目录不同终端、顺序交错、迟到和重复事件。仅记录脱敏关联和结论。原生客户端不可用时区分模拟证据与真实验证，不借用工作会话。
3. 按首个错位点修复，检查服务端归属、有效引用更新、退出清理及冷启动。按发布基线同步确有变动的集成版本和文档。复测 R1–R4，确认独立客户端、在线交接及旧端兼容。
4. 由 MA 按实际改动选择下列 Linux 检查。共享模块变更执行完整 Linux 回归，保留验收证据并单独对齐提交信息。

```sh
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just integration-assets-test
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just test-one agent_session
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just test-one session_restore
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just ci
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just docs-contract-test
```
