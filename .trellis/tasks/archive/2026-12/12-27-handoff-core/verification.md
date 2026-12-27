# 交接验证

catrice life1227-review、builder、linux、core，Codex gpt-6.3-astra medium。hack4fun /opt 私有目录。hako-test 通过，缓存跨快照复用。基于 412cabf4 工作树，重置远端源码入口时间，禁增量及 dev/test 调试符号。默认托管开启前，Ix5HBvJT 中 lifecycle_stop、live_handoff、pty_supervisor 39/39，a16635c6-eedc-4649-bde1-6f038b202720。taDeLonT 中新增 deferred_handoff 5/5，b4e04bd8-3d6a-4559-9e8b-3091bad4c545。覆盖整批预检拒绝、第三个会话失败、回滚失败保留、并发恢复与排除已停止会话、等待期间停止。Recovery 可见性警告待修复。未计入 Windows。

Linux 来宾通过 SSH 运行旧调用形状 server live-handoff --import-exe /home/tester/m5 --expected-protocol 22 --expected-version 0.9.5，compat 命名会话已创建面板。立即交接完成，status 返回 running、generation 1，随后 stop。验证了旧参数和立即交接语义，未使用历史客户端安装包。
