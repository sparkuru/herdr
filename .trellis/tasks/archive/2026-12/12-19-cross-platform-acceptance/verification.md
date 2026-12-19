# 2026-12-19 跨平台验收

## 版本与边界

- 源码 5a74cfea3f980ee451d7c864efa5f3e2bda6cb3b。保留用户修改的 .gitignore 和 development.md。git archive 加工作区差异同步，所有已跟踪文件经 sha256sum 核对。lab-aio 实际为 hack4fun，隔离目录 ~/cross1219.BmKCB6Vl。
- 本轮以 HERDR_FORK_VERSION=0.4.3 标识未发布候选 v0.9.5-sparkuru-patch-v0.4.3-0043。hako 使用既有工具链的独立副本。Windows 首次生成许可证因旧目录存在而拒绝，移开缓存中的旧清单、创建空父目录后重新生成。
- catrice cross1219-full 第 1 轮只读核对 Full CLI 及 Rust 选包逻辑。首次外部派工被审批拒绝，用户明确授权 OpenCode 后才派发此作业。macOS 探针审查及隔离 ARM 运行器由内置助手完成。未向 OpenCode 提供设备凭据。

## Windows 10 AMD64 实机

DESKTOP-PNR0UK6，dev，19045，SSH 高完整性会话。独立临时目录、显式 HERDR_HOME 和 cross1219 会话。未变更系统安装。

- 使用仓库脚本校验并暂存 ConPTY，随 herdr.exe 打 ZIP，经本机中转，Windows SHA-256 与构建机一致。运行包 e6fcde734fe855e70b9eb3f9ea961ab765f5e1e206bf92274ef73d67d28b7a4b，程序 65782f558111af1fa2c9083bff79793e80efed24091aaaed644e82f4ccdc9c5f。此处的运行包不含后续分发包的许可证等文件。
- status 初始 not_running，server 后报告 0043、协议 22、端点兼容。文件与文本可用，缺 Git 和 rg，搜索仅支持内置字面匹配。运行期 ReadWrite 独占句柄被拒绝。
- 中文带空格目录复制 ZIP 后摘要一致。创建工作区，重启后恢复一个工作区，PowerShell 返回 RemoteDemo1219。server stop --all 两次，第二次报告已停止，status 为 not_running，程序摘要保持一致。
- standalone 的 uninstall --inspect --json 返回 installed=false，符合当前单 Unix 清单边界。没有实施系统安装、托管删除、真实账号迁移或 Windows SSH 客户端断线重连。

## macOS ARM64

mba 即 ec2-i-ap-northeast-03，Tart 从关机基线 herdr-verified 克隆。来宾 herdr-mac01，tester，14.8.7。核对控制台主机公钥与 SSH 固定值，转发只监听回环。独立路径 herdr0043，来回传输的 SHA-256 均为 c619ce30cbf6d8c7391e24fd8ba306991a573b77092be2c43b79ebdcfc1ec1d2。

- 在隔离探针副本调整旧版文件名和预期摘要。原始报告在 hack4fun 的 /opt/herdr-workspace/lab/macvm-DZBRx50o/macos-aarch64/probe-vm17e29y/result.json。两次连接均为 0043，boot 627-1797660629250591000，PID 645，/dev/ttys000。Gen1 文件列表、README 预览、字面搜索、停止通过。
- 在来宾内复制至独立版本目录，用 installation record 核验并登记。迁移接受后配置摘要一致，另一根拒绝且未复制。附加模拟的第二份清单时拒绝卸载。移开后按计划摘要卸载，配置保留。重装并分别确认程序和数据摘要后清除，源配置、未知文件和 README 保留。未验证从远程客户端自动部署到 macOS。
- 第二份全新克隆确认测试目录和程序消失，基线程序、README 与主机密钥一致。两个副本均已关机回收，基线保持关闭，SSH 转发已关闭。

## Linux ARM64 与 SSH

- hack4fun 的 x86_64 宿主使用 Docker linux/arm64 和 QEMU。离线容器内 uname -m 是 aarch64，静态 ELF、版本、启动、协议 22、端点兼容和停止均通过。没有 ARM64 Linux 硬件结果。
- /opt/herdr-workspace/lab/run-SKPHkR8q/arm64-ae35853ff318 保存新版 SSH 证据。原生 amd64 客户端通过 SSH 驱动 ARM64 服务，核对 QEMU 进程、文件、预览、Git、搜索、传输和重连。README 往返摘要 85c9f48ad11b12f68a79259c1779a1ed2e841e81fc86ac4740b35cd4cb2beaad。
- 首次卡在已淘汰的 Download from，另一次只读测试卡在 Permission denied 旧文案。修正 scripts/server-lab/probe.py 和 report.py 后，在同一 RUN 下的 readonly-10918d8363a1 和 quota-5fe3cee6218f 验证权限不足和空间不足，上传失败后目录清单与摘要未变。新报告读取器也通过 matrix-TrBOr1by 的旧 arm64、readonly 和 quota 记录。探针在隔离副本运行，两脚本与本地最终摘要一致。未修改应用代码。

## Full 与故障验证

- 本机 .local/cross1219/packages/ 保留五份普通包和 Full，均附独立摘要。采用旧版跨编译及打包辅助脚本的隔离副本，替换候选版本，以全量跟踪文件摘要校验构建来源。Windows 分发 ZIP 中 exe 与实机运行包一致。macOS x86_64 只做 Mach-O 静态检查。生成五份普通包后，额外的 Windows tar 步骤因误用 Unix 文件名失败，未使用或交付该额外格式。仅使用五份完整且已校验的目标归档组装。
- release_full.py assemble 和 verify 均通过。Full 55,615,921 字节，SHA-256 de7ba16ca0f6b9f22af915689ad3d059abb975c0e7a224b314f9feeaf8217680。回传本机后六份归档 sha256sum -c 均通过。截去末尾 1024 字节、单字节损坏及用 amd64 替代 ARM64 输入均被拒绝，未发布错误输出。
- /opt/herdr-workspace/lab/run-u4qLjQuO/lifecycle-report/summary.json 记录真实 Full 到空 ARM64 来宾的安装。隔离脚本 .local/cross1219/arm.py 在设备创建时跳过预装，在临时 amd64 客户端指定 HERDR_FULL_PACKAGE。首次拒绝后仍缺少，接受后目标摘要 0395800f500bb021291e78e036eb5a0c5597bd6cf789ddf61fd9efb39e88a8d9 与本轮 ARM64 构建一致。两次停止、重连、保留数据卸载、重装和双确认清除通过。项目文件与源配置保持完整。这里使用本地包源和回环 SSH，未物理切断网络。
- hako just ci-tests 过滤 local_install_ 及 remote::attach::packages::tests::，11 项通过，含截断安装输入后重试、已有目标保护、登记失败回滚、缓存发布与锁。配套维护检查通过。没有运行全量测试。未模拟真实网络故障或执行跨版本覆盖升级。

## 桌面与现有服务

在隔离 Docker 中通过 tmux 键盘和鼠标事件操作原生 TUI。本地与远程 repo 均能预览 README、显示暂存、未暂存、未跟踪和搜索结果 3 文件 4 行。plain 隐藏 Git，预览与 RemoteDemo 搜索均通过。初次在保留搜索词时重复输入导致无匹配，独立场景以单次输入确认。一次临时客户端复用了迁移样例，停在迁移询问，换用原生探针的干净样例后通过。plain 证据位于 run-SKPHkR8q/full-7c6599e81afb。未进行人工桌面、剪贴板或拖放检查。

本机 apne3-ops-bastion-04。保留 .local/preview/herdr 0.9.5，旧预览的精确来源未重新追溯。新候选 .local/cross1219/0043/herdr 与构建端 SHA-256 同为 96bb762ec47a6192bad372b1ce3ea287fb5f883aa63eb258df93c8338cd62c0e。两端 default 服务运行 0042，协议 22、端点兼容。0043 查询本地服务显示 server_binary_stale=true、restart_needed=false。远端非交互 shell 的 PATH 无 herdr，原生 SSH 能找到 ~/.local/bin/herdr，指向 /opt/herdr-workspace/bin/herdr，版本 0042。文件、文本、Git、搜索可用。客户端没有语法高亮，本地终端图形能力未知，远端不支持图片传输。远端使用原生能力，不依赖本地插件。

两端现有样例 repo 的 README.md 已暂存，src/main.rs 未暂存，notes.txt 未跟踪。plain 不是 Git 工作区，两类目录均有 RemoteDemo。真实服务仅查询状态，未替换安装或重启。Windows 临时目录已回收。

## 用户后续授权的 0044 迁移修复

用户同意恢复本机工作区、备份和切换默认程序，保留正在运行的 0043 服务。原始迁移失败的逐文件记录已被后面的 decline 记录取代，无法断定最初失败的具体路径。检查时 44 项中 42 项相同，session.json 和 agent-detection/status.toml 不同。旧版显式 accept 遇到已完成的 decline 会直接返回成功。

- 备份旧目录、新目录和原程序，保留活动工作区。按备份通过原生 CLI 重建 8 个工作区、22 个标签页。逐项核对持久化快照的名称、目录和顺序，合计 9 个工作区、23 个标签页。重建分配新 ID，不恢复进程、历史、旧 Agent 会话绑定或原标签焦点。不向版本库提交私人快照。
- 修复显式接受、交互冲突处理及重试时的插件归属。在 lab-aio 隔离 Docker 终端实际输入 y，普通冲突保留且界面启动，其他文件复制完成。显式 accept 仍对未解冲突返回 1。符号链接拒绝且未穿透写入。更新未发布文档。
- 初版 just test 4420 通过、18 跳过。加入符号链接硬错误保护后，最终版四线程执行时 federated_client_starts_without_local_and_survives_its_restart 等待重连输入超时。相同源码 just test-one 单独重跑通过，其余 4419 项通过，18 项跳过。cargo fmt --check、维护、UI 热路径、集成资产及文档契约通过。保留并行超时风险。日志在 hack4fun 的 ~/migration0043.dPzG3jfT。
- 仅本机 Linux x86_64 候选 0044，SHA-256 37391600d96f162a48b310f3c62364e747b78114a95dc2a3866e65712958fe4d。切换后 0043 服务运行且端点兼容，迁移 pending=false。未重新接受真实账号迁移，避免与恢复后的活动数据冲突。未发布或更换远端安装。

## 0044 跨设备部署

用户追加授权升级三台 Unix 远端，重启并恢复布局，清理备份。另授权个人 PC 停止旧服务、迁移、仅保留最新安装和数据，之后由用户启动。个人 PC 不承担测试。已删除本机本轮恢复备份和经比对与旧版相同的 0042 临时二进制备份。保留本机运行中的服务和样例目录。

| 设备 | 主机 | 迁移校验项 | 工作区 / 标签页 | 部署结果 |
| --- | --- | ---: | --- | --- |
| lab-aio | hack4fun | 28 | 2 / 2 | 0044 运行，兼容 |
| pve-iidaro | ec2-i-ap-northeast-03，Linux | 26 | 6 / 14 | 0044 运行，兼容 |
| mba | ec2-i-ap-northeast-03，Darwin | 27 | 1 / 1 | 0044 运行，兼容 |
| windows-iidaro | vxworks-dev | 200 | 1 个工作区 | 0044 已安装，按约定停服 |

Unix 三台在停服后复制最终快照，迁移文件逐项核对 SHA-256，重启后核对工作区 ID、名称、标签布局和面板数量，删除本次备份。lab-aio 的旧目录是符号链接，迁移命令使用已核验的真实 XDG 根。保留 Unix 原始数据目录。恢复布局不保证恢复旧进程和终端历史。

Windows 旧版目录名为 0.9.1，实际可执行文件为 0042。新版本来自 lab-aio，程序 SHA-256 为 22d9a308eed65b89d48f26fcb83901fb0fb286031332f21e37cb726a6fe8e07f。验证 PE、ConPTY、分发包摘要、迁移文件、默认命令、服务停止及 session.json 后，清除旧 junction、旧包装器与安装树、旧 AppData 目录和本次备份。保留 D:\bin\herdr\bin 和用户主目录下的 .herdr。未启动个人 PC 上的新版服务。macOS ARM64 程序 SHA-256 为 e381272144d78bfb1269eb25a8fd457ba98a369c82726e7ab97443e26c408786。
