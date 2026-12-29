# 执行顺序
- [x] 启动前复核 git status -sb、git rev-parse HEAD，保护 .gitignore 和 development.md。执行 ssh -o BatchMode=yes -o ConnectTimeout=5 lab-aio true，核对构建缓存和资源。
- [x] Windows 先核对 hostname、whoami 和权限。按 docs/fork-release.md 构建，检查 ConPTY、中文空格路径、占用和生命周期。必要时用 python3 scripts/server-lab/windows_probe.py "$RUN"。
- [x] macOS 按实验指南核对快照、SSH 身份，运行 python3 scripts/server-lab/macos_probe.py "$RUN" 和 PTY、迁移、传输、重连验收。
- [x] Linux ARM64 核对 uname -m、file 和执行后端，按平台运行隔离 SSH 生命周期检查。
- [x] 补齐两份 x86_64 包。按 python3 scripts/release_full.py --help 执行组装及验证，离线测试和故障注入限隔离副本。记录 du -sh 结果。
- [x] 核对 .local/preview/herdr --version 和 .local/preview/herdr --remote lab-aio status，检查两端样例与桌面行为。未人工确认的交互单列。
- [x] 汇总 verification.md。仅回收本次创建的来宾和临时资源。修复后按影响面检查，共享模块变更运行完整测试。

## 用户授权的 0044 本机续作
- [x] 本机私有备份、原生 CLI 恢复、快照核对。
- [x] 修复迁移、增加 CLI 回归覆盖，更新未发布文档。
- [x] lab-aio 运行 hako just test 和隔离终端验证，校验构建摘要并切换本机程序。保持服务运行。
