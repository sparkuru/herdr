# 冷恢复实现与待验证项

执行子代理仅做源码编辑和静态阅读。以下命令尚未执行，由主会话在 lab-aio 的隔离工作区验证。未授权重启或启动实验。

## 入口和持久化

- `src/server/batch/active.rs` 为每个标准会话在批次私有目录下原子写入 `active-<API 路径摘要>`。内容仅含 `name` 和 `boot`。沿用 `batch::boot_id()`、`Startup::begin/recovery/complete` 和启动协调锁。普通启动通过 `resume_on_launch` 恢复上一系统周期活跃的命名会话和单独等待的标准会话。显式会话仍只处理自己。默认会话沿用前台启动路径。
- `Startup::reboot` 为冷恢复区分 Running 和 Waiting。同周期未知宿主、不能确认的启动周期、认证失败都不得转为冷启动。读取私有运行记录时先核对 `recovery.boot`，跨周期不解码旧票据。批次索引的 `Cold` 表示已为上次运行中的后台会话登记冷启动。
- `initiate_shutdown` 区分明确的 API stop 和系统关机。普通停服撤销登记。系统关机保留登记，沿用 Linux logind 通知和 Windows 关机探测，在清理前捕获快照，等候写入最多两秒。该期限不包括同步捕获。等待中的 stop 走 `batch::stop_waiting`。
- `session.json` 仍为 v3，面板可选 `terminal_size` 为 [rows, cols]，`last_agent` 含 agent、state 和 unix_seconds。保存于现有自动保存、关机与显式交接快照。观测和尺寸不参与布局指纹。旧快照缺失状态不推断，缺失或异常尺寸回退 24×80。
- `App::pending_agent_resume_candidates` 在重启且无前台客户端时沿用已有待恢复计划和间隔。按工作区和公开面板编号关联尺寸。有效上报命令和原生引用共享去重依据。历史状态和原启动命令不生成输入。每个服务通过已有 Custom 通知在本会话首次具备前台客户端时展示 Working 或 Blocked 观测，按通知配置投递，默认会话不聚合其他会话通知。

主会话首次远端回归发现 `work.resume` 实际为 40×120。修复后无客户端虚拟帧仅计算布局，保留冷恢复 PTY 尺寸。待复测启动时的 `stty size` 和恢复后通过 `pane.send_input` 再次读取的尺寸，两次均应为 31×97。

## 建议验证

```sh
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just test-one agent_reboot
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just test-one agent_resume
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote cargo nextest run --locked --test session_restore --test lifecycle_stop --test live_handoff --test pty_supervisor
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just check
```

主会话按项目平台限制选取检查并确认过滤器命中。新增集成用例 `agent_reboot_recovers_running_and_single_wait_once_without_named_clients` 在停妥隔离宿主后重建上个周期的测试记录，以 shell 标记验证后台恢复尺寸和次数。它不验证真实系统重启、Windows 原生会话结束、真实 Agent 历史、外部命令执行结果或桌面通知可见性。

## 主会话
AfoALcTK 22f7492f-0ae2-4fbc-8974-93dfc3309e70，84 项 83 通过。后台恢复尺寸应为 31 97，实得 40 120。life1227-reboot 修复后复测。life1227-check 审查提出首检查点、陈旧代次和取消关机问题，分别交由 life1227-ownership、core 与 wire。

UM7JHb5s，110/110（5b03b1c0-82c4-41d9-87d9-a47f439aa9e0）通过，保留 31×97 断言。Linux x86_64 Debian 13 KVM herdr-life-linux，0.9.5 SHA-256 309ec532fbe9e95435aa9f4097a3b8b4e681e0d5e601c314a2847f9dbe9854e4。从 AfoALcTK 热交接，三个模拟进程 1066、1100、1134 及 TTY 保持，超过缓冲后接管无重复输入。首次旧候选关机后读取面板过早，脚本改为限定重试只读查询。在 UM7JHb5s 同一来宾两个隔离目录分别运行 before-waiting 与 before-running，启动周期 4b99bf7f 至 e158be71。关机前 server terminals --all --json 分别列出三个 waiting、三个 online，各含一个 snapshot_only。通过 QEMU ACPI 正常关机后重启，两组 after 首次运行通过。六个模拟对话的历史和一次性输入吻合，各排除一个 stopped。测试没有使用真实模型或验证通知的屏幕呈现。

Windows HERDR-WIN01 tester，a6V6rDni，0.9.5 03bf947246a0ca643ce891a9d6e36ba911825feee96b130f47a5530b2e153080。之前同一启动标识、关机事件误撤销和旧占用标记问题已修复。m4r 与 m4w 分别为在线关机和批量交接后关机。系统正常重启，FILETIME ms 13442858187500 → 13442858906500。默认、project-a、project-b 各恢复一次，分别为 7160/6212/5472 与 6644/6796/6992。各组 stopped 排除。历史输入保持 1 次，发送验证输入后共 2 次，stop --all 成功。模拟对话，未核实桌面通知。
