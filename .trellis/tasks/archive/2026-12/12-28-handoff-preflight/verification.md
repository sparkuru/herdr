# P0 在线交接预检验收

## 范围与来源

基于 master 9a587b7a 的未提交源码。Catrice 作业 preflight1228 使用 OpenCode 默认配置。server 负责 API、发送端和映射检查，cli 负责状态与隐藏命令，ssh 负责远程策略，contracts 负责外部命令测试，lab 负责隔离探针。MA 整合共享类型、审查失败分支、核对快照和独立执行验收。保留 fork 禁用应用自更新的原有逻辑。

## Linux x86_64 隔离复现

构建主机 hack4fun。0070 和 0071 的二进制 SHA-256 分别为 9729eaded4b03546a7e0c3e9f4dedd994ce40e1e1b39965b0c0ee659fda715fe 和 52802500f48b3540ee5e272b0e3349dd75caf3fee0c447c6c86b15573590973f，与发布记录一致。为制造混合会话，在临时容器里显式关闭旧服务的 supervisor，再通过一次性导入入口启用新服务的 supervisor。每次独立 HOME、Herdr 目录和 socket，不接入用户默认服务。

1. 原版 0070 创建直接托管窗格，在线交给原版 0071 后创建独立托管窗格。再次发起交接返回 mixed PTY handoff is unavailable，两个实际 TUI 以退出码 1 断开，Shell 仍在。
2. 新 CLI 对 0070 和 0071 旧服务均显示 unknown，拒绝调用旧交接路径。服务 PID 与 Shell PID 保持，终端可继续读写。未运行时 status 没有启动服务。
3. 分别从 0070 和 0071 直接托管窗格移交给开发版，状态从 ready 变为 mixed_pty_ownership 阻塞。旧 CLI 和新 CLI 分别请求交接后，两个 TUI 的原有稳定 socket、进程和窗格标识保持，两个 Shell 均可读写，双方仍然收到输出。首次探针在首帧前记录了临时 socket，修正为收到指定输出后再记录稳定连接。
4. 独立托管会话在线交接成功，服务 PID 更换、Shell 和 supervisor PID 保持，读写正常。以上仅证明已知阻塞条件安全拒绝及正常路径可用，未实现混合 PTY 移交，未验证所有交接中途故障的回滚。

## 交互复核

未来安装含本改动的版本后，在独立终端执行 `herdr status` 或 `herdr --remote lab-aio status`，对照能力和当前会话就绪性。无需在工作会话尝试交接。旧客户端与旧服务的组合仍有原有限制。

## 自动化验证

- Linux x86_64，使用 hako remote 创建隔离快照。4 GiB 下 rustc 编译测试被 SIGKILL，降低测试调试信息后仍超限。同一远端快照仅本次使用 9 GiB 容器及 herdr 测试包 debug=0，未修改仓库资源配置。最终源码和远程构建输入按文件校验。
- 交接、就绪性和状态专项 151 项通过。共享模块全量回归使用 Linux 范围的 just ci 和 just docs-contract-test，4855 通过、21 跳过，174 项 Python 维护测试、6 项架构检查、集成资源和文档检查通过。fork 排除的工作流按规则跳过。未跑 Windows 交叉阶段。
- SSH 安装决策验证使用 tests/machine_setup.rs 的模拟 SSH，覆盖旧端、受阻和交接失败后即使输入同意也不执行 stop。未对真实机器进行安装或换服。运行时实验使用容器内真实 Herdr 服务、Shell 和客户端，未连接实际工作中的 Agent。
- 全量回归后，response 作业将预检 API 改为标准 SuccessResponse，保留 CLI 的 state 和 reason。重新生成 docs/next/api/herdr-api.schema.json，最终快照格式、Clippy、88 项相关测试与五项隔离探针全部通过。未在此小修后重复全量回归。
- 最终 20 个变更的源码、测试及文档文件与远端快照 SHA-256 一致。实测开发版 SHA-256 为 f475bd3d04a50c0e0dbb097f2b0a2f41524f86665ceb6649743e665737a60d0b。临时验收目录已清理。六项 OpenCode 作业完成审查，Catrice 已结束。原始日志在本地忽略目录 .local/preflight1228/。
