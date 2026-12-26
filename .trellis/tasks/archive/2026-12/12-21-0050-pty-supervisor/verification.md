# Linux amd64
herdr1226-supervisor 第一轮，MA 审核独立进程实现。hack4fun 的 herdr-build.tSYTJxPV 隔离快照为 953c60c5 加 main.rs、platform/mod.rs、pty_supervisor 模块及测试。cargo test --locked --test pty_supervisor -- --test-threads=1 通过 6/6，5.38 s。覆盖控制进程失败、原 Shell/TTY 与子进程、偏移、背压、提交确认丢失、旧控制者和错误实例拒绝。每 PTY 一个进程，1 MiB 窗口、8 条连接、30 秒租约、24 小时脱离保留。实际开销待测，应用服务接管另见 05。

herdr-build.ckvTMowl，wb1226-4PD7QnXY，在隔离容器按设备完整标签核验后执行 docker top。三窗格各有一个 --internal-pty-pane-v1，进程 RSS 各 17436、17788、17276 KiB。另一次 17744、17600、17872 KiB。包含共享代码页，不能直接相加视作独占内存。Server 分别为 50588、50688 KiB。
