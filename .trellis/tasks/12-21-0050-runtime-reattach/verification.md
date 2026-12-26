# Linux x86_64
herdr1226-reattach 第一轮。hack4fun herdr-build.W8foNCyP，953c60c5 加 Supervisor 和重接源码。HERDR_PTY_SUPERVISOR=1，原默认路径保留。cargo test --locked --test live_handoff supervised_ -- --test-threads=1 通过 3/4。交接、回滚及确认丢失通过。崩溃的原 Shell 已产生 done，客户端在 tests/live_handoff.rs:2200 连接被拒绝，交回原作业。

第二轮确认 API Ping 在客户端 socket 重绑之前可达。仅对 ConnectionRefused 和 NotFound 限时重连，保留握手、原 Shell、变量、TTY、尺寸和输出断言。herdr-build.3GRPFhX3 同过滤 4/4 通过，3.87 s。运行时默认保留直接 PTY，启用需 HERDR_PTY_SUPERVISOR=1。
