# 实施与验证顺序

审阅批准后从 handoff-core 子任务开始。父任务负责集成审阅。每项实施前补读完整 architecture.md，按共享运行时、持久化及身份变更做风险审查和 roundtable。先记录现有测试覆盖，再改动相关边界。
1. handoff-core 先定义宿主能力、预留、控制权、恢复和 stop 契约，再实现 CLI 和启动协调。故障注入覆盖预检、部分提交、确认丢失、并发启动和回滚失败。旧协议和旧 SSH 调用作为兼容基线。
2. handoff-linux 验证等待输出与重新接管后再开启默认托管。handoff-windows 先验证独立运行副本和 Job 生命周期，再接入同一契约，实测原目录覆盖。任一平台失败不放宽保活条件。
3. agent-reboot 先处理活跃清单和旧快照，再接入系统通知、后台恢复与提示。分别验证正常运行、已停止、已交接三种状态下的重启。
4. handoff-acceptance 汇总以上结果。隔离 Linux 和 Windows 来宾中使用多会话和两个兼容构建。只重启实验来宾，不操作真实用户安装或重启开发主机。核对版本、宿主来源、PID、TTY 或 ConPTY 交互、进度、截断提示、API、对话身份和退出清理。区分真实 Agent 实测与模拟覆盖。更新 docs/next，记录未覆盖项。

## 检查命令
构建测试由主会话在可信远端执行。下列命令按涉及范围选用，确认命中过滤项，集成测试按二进制名执行。共享模块改动后统一完成完整检查。
```sh
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote cargo nextest run --locked --test lifecycle_stop --test live_handoff --test pty_supervisor
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote cargo nextest run --locked --test session_restore
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just test-one agent_resume
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just check
```
Windows 依据 scripts/server-lab/README.md 验证来宾身份和完整包后执行原生实验，交叉编译不能替代运行。若更改面板热路径，按项目规范核对 1 与至少 15 面板的开销。遇到不可判定的所有权保留现场，不通过删除恢复清单或强杀宿主重试。
