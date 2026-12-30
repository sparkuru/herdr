# P1 混合 PTY 在线交接验收

## 来源与范围

在本地 master 的 `0310d72b` 基础上开发。Catrice 作业 `mixed1228` 使用 OpenCode 默认配置。五个作业分别为 `mixed1228-runtime`（发送、接收、确认）、`mixed1228-map`（票据与 FD 映射）、`mixed1228-api`（能力、CLI、SSH）、`mixed1228-identity`（Agent 身份回归）、`mixed1228-probe`（隔离探针）。MA 负责接口、故障边界、审查和独立验收。

通过 `HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote` 创建 Linux x86_64 快照。在同一快照的 hako 容器中执行格式化、schema 生成、Clippy、测试和隔离实验。测试容器内存 9 GiB，仅远端快照设置 herdr 测试包 debug=0。27 个源码、测试和文档文件与远程输入逐项 SHA-256 一致。未切换真实服务或已有安装。

- 回归和最终探针使用同一份 debug 二进制 `f6fc834889949099dff5969daf2f7d1430a4b341c7af752b91c00034039244e5`。
- P0 同版本号对照 `99dc38090212f2717bea76a84beddae7ca3fcfe9ac8d07fa0a7010232fd326d6`。
- 0070 和 0071 分别取自 `0070-8c763b66` 和 `0071-e4146ac8` 发行包，二进制 SHA-256 与 P0 验证记录相同。

## 最终隔离结果

每个场景独立运行在容器临时目录，使用专用 socket、配置和真实 Shell。混合组合从关闭 supervisor 的旧服务移交到启用 supervisor 的开发版，再创建独立托管窗格。普通工作会话不需要改变启动方式。

- R1 — legacy70、legacy71、mixed70、mixed71 通过。新 CLI 拒绝向旧服务发起混合请求。开发版拒绝旧请求，实测 0070、0071 和同版本号 P0 目标均不能通过同一子进程的能力协商。原两个 TUI 进程和已建立的连接保留，序号输入正常。两端均为旧版仍有 P0 已复现的断连风险。
- R2 — mixed70、mixed71、direct、supervised 通过。两组混合各有两个直接窗格和两个独立窗格。切换后服务 PID 改变，原 Shell、长期子进程、控制终端、工作目录、工作区、Tab、Pane 和 helper 身份保持。成功时原 TUI 会退出，重连两个客户端后可输入。探针使用长驻进程替身，另由 `tests/live_handoff/mixed.rs` 验证合成 Agent 的会话绑定、名称及更换会话时清除旧名称。没有操作实际 Codex 或 OpenCode 对话。
- R3 — rollback 通过。旧目标拒绝、连接超时、接收端在恢复运行时后退出，三次均保留服务 PID 59、helper 93 和 112 及两份直接 PTY，无残留导入子进程。重新连接后逐窗输入只执行一次。目标无响应时发送端可能暂时等待，即使连接未断开。
- R4 — partial_claim、lost_owned、late_owned 通过。第一个 supervisor 认领后注入可恢复中断，只继续处理剩余项。丢失确认时独立核实完整记录和 supervisor 所有权。延迟确认时第 5.56 秒返回未确认，旧进程 3817 隔离保留两份直接 PTY，新服务 4040 正常读写。第 8.67 秒完整证据到达后旧进程释放退出。连续心跳和输入回执未发现双读或重复执行。若始终没有证明，旧端会继续隔离保活。不能保证任意崩溃后恢复或自动回滚已经提交的交接。

## 复核说明

测试前期排除了探针把 /dev/tty 别名误判为终端丢失、选择了后台窗格和按连续字节匹配增量绘制的问题。最终探针检查控制终端编号和进程出生时间、客户端连接及新绘制输出，每条带序号的输入仅发送一次。10 组分别完成清理。原始记录在本地忽略的 `.local/mixed1228/final.log`，探针为同目录 `probe.py`。

只读人工复核可在未来安装新版后从独立终端执行 `herdr status --json`。混合会话预期同时声明 `live_handoff_mixed_v1`、`live_handoff_preflight_v1` 并报告 `unknown` 和 `target_unconfirmed`。此时还没有启动接收端。日常使用无需手动交接。

## Linux 自动化验证

- 远端生成并回收 API schema。修正单测环境默认禁用 supervisor 导致的协议分支误判，分别覆盖可用、不可用、协议及版本不符。专项 32 项通过。
- 最终 `just ci` 与 `just docs-contract-test` 通过。格式、Clippy、Rust 4886 通过和 21 跳过、174 项 Python 维护测试、6 项架构检查、集成资源及文档检查均完成。SSH 使用 `tests/machine_setup.rs` 的模拟环境，覆盖显式交接失败后禁止停服。未执行 Windows 交叉或其他平台验证。原始记录见 `.local/mixed1228/ci.log`。
- 五项 OpenCode 作业经 MA 审查通过，Catrice 已结束。已移除远端隔离探针和本次对照二进制副本。P1 已在本地提交为 `503a94e8`，未部署。
