# macOS 原生实测

2026-12-16，用户授权通过已有 SSH 别名 mba 使用 wkyuu 普通账号。设备最初连接超时，恢复在线后使用严格主机密钥检查。实际主机 ec2-i-ap-northeast-03，macOS 14.8.9（23J631），arm64。按 Apple Silicon 真机低风险补充记录。未使用系统安装或默认会话。

- 取 dist/0040-446bbc27 的 macos-aarch64 包内 herdr，提交 446bbc278661e7e1a1be30c5151541bc3d995aac，远端程序 SHA-256 为 4dc042cb323e1bd23885b67baf6b00505b0644d2658fc783406be21a9a384881。
- 在 mktemp 创建的 /tmp/herdr-lab.DxM6WK67 内设置独立 XDG_CONFIG_HOME、XDG_STATE_HOME、XDG_DATA_HOME、XDG_CACHE_HOME。所有 CLI 操作指定 --session mbadx67。连接前 status --json 为 not_running，文件能力未知。
- 两次独立 SSH 标准输入输出连接，工作目录 repo，执行 ../herdr --session mbadx67 remote-client-bridge。使用 tests/fixtures/endpoint-hello-v1.json 和 tests/support/mod.rs 对应的端点控制帧直接进行握手。未使用桌面 TUI 或本地插件。
- 运行中 CLI 和服务均为 v0.9.5-sparkuru-patch-v0.4.0(0040)，协议 22，端点代次 1，兼容。Git 声明可用，未验证 Git 操作。rg 不可用，内置字面搜索可用。两次均从 Context 获取隔离根目录，Fetch List 列出 README.md，Read 返回 RemoteDemo Mac，SearchLiteral 命中 README.md 第 1 行。
- 首次断开后通过 pane run 和 pane read 验证 w1:p1 的 hostname、pwd、tty、stty size 和 shell PID。PTY 为 /dev/ttys002。再次连接后读到 RECONNECTED-98547 和 24 79，shell PID 98547 与服务 boot_id 98545-1797392659524713000 均保持一致。
- 仅对 mbadx67 执行 server stop，复查 running=false，服务及 shell PID 已消失。核对进程命令后结束本次 caffeinate -i -t 1200，清除本次随机目录并检查不存在。日常会话未操作，未进行全机数据差异审计。
- 未验证 Intel macOS。安装替换、卸载、异常退出和快照还原仍须使用 Apple 硬件上的可恢复虚拟机。
