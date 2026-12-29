# Windows x86_64 实测

2026-12-16，用户已同意 Windows 许可。lab-aio 的 windows-zSb2kBiG 使用用户提供的 Tiny11，Windows 11 Pro x64 10.0.26300.9457。介质摘要和 VM UUID 见父任务。KVM 仅挂接专用虚拟盘和只读介质，无宿主目录共享。限制来宾网络，仅通过宿主 127.0.0.1 的 49272 转发 SSH。以控制台指纹固定 Ed25519 主机公钥，登录 herdr-win01 的非管理员 tester。手工生成 SSH 主机密钥后需将私钥权限限制到 SYSTEM 和 Administrators，否则本机管理员的单独授权会触发服务错误 1067。

- 已校验 Windows ZIP 0040（446bbc27），herdr.exe SHA-256 为 19bb4402206c2b639546115956e6bc2c05f857c2b9cabaff86ba771693fb675b。保留包内 ConPTY。MinGit 2.56.1.windows.2，rg 16.0.0。
- Linux 客户端为 3ec1b907 的 0.9.5，初次 status 发现兼容的 0040，未运行时能力未知。冷连接报 server closed connection。另开 SSH 保持 tester 的 herdr server 前台运行，客户端拒绝重启后正常连接。Linux 0040 复查 status，双方均为 v0.9.5-sparkuru-patch-v0.4.0(0040)，协议 22，端点 1，detached_server_daemon 为 false。服务声明文件、预览、Git、搜索、字面搜索可用。
- 原生 TUI 实测 PowerShell 输入，ConPTY 从 101 列调至 131 列，中文 空格.txt 的终端读取和 Files 文本预览成功。未使用本地插件。
- 原生下载失败，显示 Outside workspace，客户端无落盘。0040 的 src/platform/workspace_files.rs 仅在 Linux 启用 CAN_RECEIVE，Windows 不提供上传，U 未打开上传框。另用 SFTP 下载并回传同一文件，双方 SHA-256 为 2ef5c3e49c2a64e7759316ab42cb633fd21f79d59af1547c11483a228a8ecc04。此对照不计入原生传输成功。测试设施任务记录产品限制，未修改应用。
- probe-yrvzcgss 在客户端断开后重新连接，输入和状态查询通过，同一服务 PID、程序摘要不变。前台服务由独立 SSH 连接维持，未证明服务能脱离该连接。
- 干净关机后 qemu-img check 通过，保存系统盘、OVMF 与 TPM。用新差分盘完成测试，停止服务并关机，再从三份原始状态启动。复核固定主机公钥、身份、安装、ConPTY、Git 状态、文件清单与摘要。before.txt 和 after.txt 逐字节一致，SHA-256 为 5808bc3157dc1302379cd9e62257a1967b161a32aa71c08d50532b86ec2fd2a7。服务 not_running，上传文件无残留。
- 已停止 QEMU、TPM 与转发，回收 Docker 客户端。保留 lab-aio 私有实验目录、离线快照、差分盘及实验凭据，不发布。宿主安装、配置、样例一致，原有两个进程 PID 和启动时刻一致。数据组有 agent-detection/status.toml 更新，新增两个进程来自其他构建目录 builds/release-9NOj3J4t/baseline，均未干预。不能声称全机状态完全不变。
