# 联合验收与边界

## 环境

主会话使用真实 SSH lab-aio 核对 hack4fun，构建与测试在 /opt/herdr-workspace 私有目录。Linux 与 Windows AMD64 仅在隔离虚拟机中重启。源码基线 412cabf4。Linux、Windows 运行二进制均为 0.9.5 开发构建，按 SHA-256 区别，非发布包。详见[各阶段记录](../12-27-agent-lifecycle-roadmap/verification.md)。

## 场景

| 场景 | 证据 |
| --- | --- |
| 终端输出超过尾缓冲、交接、服务崩溃、真正关机 | [M1](../12-27-handoff-acceptance/verification.md)，两端原生进程，热替换和崩溃分开测试 |
| 原工作区删除、错误目标、回调与焦点 | 两端 before-takeover，删除前先 background，已消失的工作区和旧面板均拒绝，挂到另一工作区后保持原 PID |
| 重启源服务、目标再次交接和冷恢复 | [M5](../12-27-agent-session-takeover/verification.md)，Linux 双向 default，Windows 命名会话，输入计数和对话 ID 单独断言 |
| 并发、控制权、权限和版本 | Linux 实进程及 Rust 契约测试，Windows 原生控制者测试，旧端点兼容测试。未在 Windows 虚拟机逐项重复 Linux 的故障注入 |
| 重启时尚有接管事务 | handoff_takeover_reboot_reconciles_each_durable_stage_once，模拟启动标识，核验准备、确认、部分持久化、完成、旧日志和冲突。未知身份或布局冲突拒绝继续，不凭 PID 猜测 |
| 后台显式停止和冷恢复重复引用 | 拒绝停止保留管理入口。pool_and_pane_resume_linked_conversation_once_in_every_order 验证六种顺序和四种布局 |

## 限制

模拟 Agent 是实际 PTY 或 ConPTY 上的小程序，使用受控对话、输入历史和回调。未连接真实模型服务，未验证各厂商账号或云端会话保留。普通客户端进程和控制端点实测，不含用户本人桌面鼠标验收、系统通知观感或所有旧发行版。历史 SSH 参数通过实际 SSH 执行。未变更本机和开发主机已有安装或默认会话，未推送。只读检查两端默认服务为 0060，均支持文件、文本和高亮预览、Git、搜索，图片为彩色缩略图，Kitty 图形未确认。旧服务不代表候选版的生命周期能力。

## 质量检查

首轮全量 4662/4664，修复托管分屏 follow_cwd 的进程组查询并以仓库生成器刷新 docs/next/api/herdr-api.schema.json。三路并发运行大量面板的 live_handoff_carries_more_panes_than_one_scm_rights_message 出现流提前关闭，未修改该断言。恢复 hako 默认单路，80b77f9f 运行 4669 项全部通过、跳过 21 项，just check 完成。另见下方最终构建记录。

## 最终构建

- 远端快照 vaWEJyWX。源文件、测试、API 文档及 Windows 探针逐文件 SHA-256 与工作区一致。Linux 0.9.5 79826ad0f5834719c22173277f55454138f1c0784a56073a10b89d9338f00e16，和本地 .local/preview/herdr 摘要一致。保留旧预览副本，不替换安装。安装的 0060 服务保持运行。
- 默认单路 just check 通过。nextest 8555d05e-9b8d-40a3-b258-8f3498678e4a 运行 4669 项全部通过，另有 21 项跳过。维护 174、热路径架构 6、集成资源 28、文档 7 通过。fork 无上游 workflow，相关 5 项跳过。hako 脚本、格式、Linux Clippy 及 Windows lint 通过。Linux 测试运行期间只更新了 Windows 专用的 ConPTY 回收，随后该版本 Windows 交叉构建、lint 和原生宿主 2/2 通过。
- 当前工作区预览 CLI 0.9.5，在 apne3-ops-bastion-04 和 hack4fun 只读查询默认服务。私有协议 22，端点 generation 1。本地显示 server_binary_stale，远端未显示过期。两端 repo 核对了 staged、unstaged、untracked，plain 在 Git 仓库外。用户原始内容保留。

[Windows 最终复验](../12-27-handoff-windows/verification.md)使用 0a1ec886 的独立宿主，完成首次普通启动、确认停止和旧副本清理。接管释放时有一条连接断开日志，后续同进程进度和交互通过。Linux、Windows 测试虚拟机均已关闭。授权只作本地提交和任务归档。
