# 联合验收

构建基于 412cabf4 及本轮未提交代码。主会话在 hack4fun 私有 /opt 工作区经 hako 构建，独立 x86_64 KVM 为 Debian 13 和 Windows。只重启来宾。使用脚本中的交互式模拟 Agent，未导入个人凭据或连接模型。

- [控制契约](../12-27-handoff-core/verification.md)覆盖预检、回滚、丢失确认、旧 SSH 命令形状与等待期停止。
- [Linux](../12-27-handoff-linux/verification.md)和 [Windows](../12-27-handoff-windows/verification.md)分别记录独立主服务崩溃。Windows 热交接后完整替换安装树，Linux 和 Windows 均跨两个不同摘要的兼容构建。
- [重启](../12-27-agent-reboot/verification.md)覆盖热交接后等待与仍在运行时正常重启，均排除已停止的会话。两平台均检查历史、输入计数和停止。恢复提示依靠状态测试，未人工观察系统桌面通知。
- [终点验收](../12-27-agent-lifecycle-acceptance/verification.md)记录后续跨会话恢复和代码检查。旧参数用真实 SSH 连接执行，未测试独立旧客户端安装包。可见输出截断提示由测试覆盖，未人工点击确认。
