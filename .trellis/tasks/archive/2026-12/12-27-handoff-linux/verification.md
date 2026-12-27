# Linux 托管验证

life1227-linux 实现等待和输出窗口。hack4fun 的私有 /opt 工作区，快照 hfHUYHce，412cabf4 加托管层和 pty_supervisor 测试。基线 6/6。叠加后首轮复用旧产物，排除。触碰入口和测试重新编译后 8/8，包含 pty_supervisor_wait_drains_and_resumes_at_a_safe_tail 和 pty_supervisor_cancel_wait_preserves_online_and_crash_backpressure，7.955 s。此处只验证宿主契约，尚未默认启用。

life1227-default 启用默认托管，6FmDT1xl 三组集成 48/48，包含后连接客户端截断通知。Linux 独立 Debian 13 KVM herdr-life-linux，普通用户 tester，AfoALcTK 0.9.5 SHA-256 998543f40aabd2d920e9935a90e09fce312c03aba0ba1b989ac543aebd1f1c41，脚本修复 CLI 解析后 crash /var/tmp/m1d 通过。模拟 Agent 1086 /dev/pts/1，宿主 1078，主服务 1065 被终止，tick 113 到 115，接管后输入总计 2 次，stop 清理。
