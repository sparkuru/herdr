# Rosetta 补充验收

2026-12-16，ssh wkyuu@mba，主机 ec2-i-ap-northeast-03，macOS 14.8.9（23J631），uname -m 为 arm64。执行 arch -x86_64 /usr/sbin/sysctl -n sysctl.proc_translated 返回 1。这里只覆盖 Intel 用户态转译，完整 Intel macOS 来宾仍未验证。

- dist/0040-446bbc27 的 macos-x86_64 归档通过随附 SHA-256 检查。解包前后两端程序摘要一致，为 fc67f328071046d873a1cb62de2f36cdffd4a5775bc2e81b036369e4913ea8c1。file 报告 Mach-O 64-bit executable x86_64。用 arch -x86_64 启动 CLI、前台 server 和 remote-client-bridge，status 目标架构 x86_64，版本 v0.9.5-sparkuru-patch-v0.4.0(0040)，协议 22，端点代次 1。
- 在 /tmp/herdr-x86.lSA7Ik34 隔离程序、样例及 XDG 四个目录，使用命名会话 x86lsa7ik34。初始 status 为 not_running。首次 Context 返回 HOME，工作区路径校验中止，未向该目录发出文件读取请求。随后在握手并取得快照后通过 pane run 将 w1:p1 切换至实验 repo，再核对 Context 的根目录。
- 两条独立 SSH 连接均通过端点握手、List、Read、SearchLiteral，命中 README.md 第 1 行 RemoteDemo Mac。Git 能力已声明，search 为 false，literal_search 为 true。两次 pane run 和 pane read 分别确认 X86CHECK1 和 X86CHECK2 标记，工作目录为 /private/tmp/herdr-x86.lSA7Ik34/repo。服务 boot_id 均为 44243-1797402081066209000，shell PID 均为 44244，PTY 均为 /dev/ttys002。
- 仅停止该命名服务，复查 not_running、套接字消失、服务及 shell PID 已退出。回收临时目录并确认不存在。未替换日常安装，未使用默认会话，未审计全机文件差异。
