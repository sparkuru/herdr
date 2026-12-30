# 0080 Stable 候选
- 0071 e4146ac8 → 46eed86654f7aa4831794a9561af4218e6dc2c7d。未发布、未推标签或分支。dist/0080-46eed866/ 内有 upload-manifest.json、remote.sha、logs 和 release-notes.md，正文待确认 a78bf92247dd2b37c834fbc509991580ad3475a2c304ee7616457fa462c359a0。
- lab-aio hack4fun。最初 machine_setup 超时、70 PTY 交接失败。去调试符号并用 4096 PID 上限，保留默认测试并发。修复 Windows cfg，macOS openat 权限参数改 c_uint，原 af70570f 被取代。recheck.log 完整 just check 5262 通过、23 跳过，Windows lint、文档均通过。3351 输入摘要与最终干净检出一致。移出旧 notices 后重新生成。release-docs-check 通过。
- Rust 1.96.1、Zig 0.16.0，五平台，Linux x86_64 原生、aarch64 QEMU、Windows Wine 两种格式均核实版本。Wine 初始化 syswow64 警告。Windows 326 文件一致，macOS 双架构静态核实，未跑真机。Full verify 通过，14 项摘要一致。
- 沿用 0071 隔离 socket 性能脚本。10s 隐藏 -11.2%、可见 -7.3%，60s 两轮 hidden50 6.250 → 6.408 (+2.5%)、visible30 4.500 → 4.500。meter.csv 记录客户端与服务端。远端 /tmp/agent.mS6Is3 已清理，tmux 已结束。正式安装及运行服务未改。

## 正式发布与安装核验

用户编辑后确认正文 SHA-256 357157cfebc0c9090e0d40f0d610e5baeb8a448571cf0cfe9cb6d8c15f343528，取代候选摘要。另行授权发布。仅推送附注标签 v0.9.5-sparkuru-patch-v0.8.0-0080，远端解引用为 46eed86654f7aa4831794a9561af4218e6dc2c7d。GitHub Release 503813864 已公开并回读 Stable、Latest。草稿和正式页均核对标题、正文及全部 14 个附件名称、大小、状态、SHA-256。证据见 dist/0080-46eed866/logs/github-{draft,published}.json。

五台已有安装均回读 0080。三台 Linux x86_64 与一台 macOS arm64 的默认服务保持 0071，状态兼容。Windows x86_64 本地服务保持未启动，安装包 326 文件核对一致，原远程客户端及子进程保留。未执行服务交接或重启。
