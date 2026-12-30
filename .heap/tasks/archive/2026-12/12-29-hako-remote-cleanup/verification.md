2026-12-29 MA 在 lab-aio (hack4fun) 核对当前主机规则。旧快照 herdr-build.1vL0bWOV 通过日志、checkout key、源码哈希、目录身份和占用核对后，在锁内清理，连同相应 current 指针。没有清除其他 checkout 的缓存状态。建立 lsf 私有 0700 的 /opt/agent/herdr。

herdr1229-hako、herdr1229-hakocheck 分别实现及测试。首轮工具安装和 wrapper 测试成功，运行中脚本发生编辑导致外层 shell 返回 2，已按最终文件独立重跑。见 .local/herdr1229-hk{1,2,3}.log。最终 just hako-test、空字符串、空格、美元符号参数验证通过。第二次故意退出 37，原样返回 37。连续两次 target 与 tools 的设备号和 inode 完全一致。三个临时目录均不存在，HOME 下 herdr-build.* 为零。未模拟断网或终止 Docker daemon。无法确认清理时必须报告残留，不扫删已有目录。
