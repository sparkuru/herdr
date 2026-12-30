# 实施与验收
1. 按跨平台协议与终端身份高风险工作组织实现、运行时和独立审查。先固定 tests/windows_supervisor.rs 的写入隔离、断连恢复，tests/windows_server_security.rs、tests/live_handoff.rs、tests/pty_supervisor.rs 与 PORTS 既有行为。检查命名管道访问、版本比较和源映像替换的风险。
2. 单独交付 PORTS 后端与 Windows UI/CLI，测 SSH 双向数据、并发、退出、冲突、重启及进程回收。再实现 Windows 受托管会话交接与故障注入，最后接入跨平台本地启动和进度，更新 docs/next 三语及相关规范。
3. 主会话使用 HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just test-one ports 等定向检查。共享模块变更后跑 just check。Windows x86_64 在 lab-aio 隔离工具链执行 just windows-lint 和带 ConPTY 的候选构建。只在实验机隔离运行，记录宿主、版本、进程创建时间、PID、连续输出与键盘输入、布局焦点、旧客户端恢复和监听归属。分别测 0080 旧端、新旧支持端、损坏包、接收超时及多客户端同时启动。不能以静态检查替代 Windows 运行验收。
4. 每阶段失败先保留证据，服务归属不明禁止强杀或再次切换。阻塞时报告未验证项，保留可独立验证的进度。无发布或替换安装操作。
