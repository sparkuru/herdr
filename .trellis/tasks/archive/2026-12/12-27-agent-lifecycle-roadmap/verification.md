# 路线图验收入口

- [M1 服务、崩溃和系统重启](../12-27-handoff-acceptance/verification.md)
- [M2 终端身份](../12-27-terminal-ownership/verification.md)
- [M3 后台池](../12-27-agent-background-pool/verification.md)
- [M4 跨工作区](../12-27-agent-workspace-attach/verification.md)
- [M5 同机接管](../12-27-agent-session-takeover/verification.md)
- [M6 终点、构建、故障矩阵及限制](../12-27-agent-lifecycle-acceptance/verification.md)

主会话统一调度 catrice life1227。Codex gpt-6.3-astra medium，工作区基线 412cabf4。用户选定显式移入后台的 A 独立存活，留在被删除工作区的 B 退出。后续本地提交已授权，不推送。

| 分工 | life1227 作业后缀 |
| --- | --- |
| 契约、环境与复审 | review, builder, check, poolreview, audit |
| 主机、启动与恢复 | core, linux, default, win, wire, reboot, ownership, discoverfix, foreground |
| 后台池、挂载与跨会话 | pool, poolrestore, route, transfer, takeover, repair |
| 原生探针与使用说明 | accept, e2e, docs |

最初基线 412cabf4，代码提交父节点 3fc6d78a。期间 907c676f 和 3fc6d78a 仅更新 readme.md，保持原样。
