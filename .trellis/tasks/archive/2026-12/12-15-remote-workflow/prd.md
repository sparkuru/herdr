# 单命令远程工作流

承接 SSHX 迁移评估（本地研究 `12-15-remote-minimal-footprint/design.md`）。原任务保留研究结论，本任务负责分期交付和集成验收。短名表示依赖引用，优先级不代表执行授权。

| 优先级 | 短名 | 子任务 |
|---|---|---|
| P0 | paths | [复制远程文件路径并插入原目标终端](../12-15-remote-paths/prd.md) |
| P0 | paste | [区分图片暂存和路径发送结果](../12-15-remote-paste/prd.md) |
| P0 | download | [从远程 Files 下载完整普通文件](../12-15-remote-download/prd.md) |
| P0 | upload | [向选定远程目录上传普通文件](../12-15-remote-upload/prd.md) |
| P1 | transfers | [管理传输任务与多文件拖放](../12-15-remote-transfers/prd.md) |
| P1 | ports | [管理工作区 SSH 本地端口转发](../12-15-remote-ports/prd.md) |
| P1 | workgroup | [在本机保存工作区配置并按需恢复](../12-15-remote-workgroup/prd.md) |
| P2 | actions | [提供本地工作区命令收藏与操作](../12-15-remote-actions/prd.md) |
| P2 | plugin-declarations | [展示本地插件声明的能力和授权范围](../12-15-remote-plugin-declarations/prd.md) |
| P3 | ssh-only-study | [评估受限主机的显式 SSH-only 模式](../12-15-remote-ssh-only-study/prd.md) |

## 集成验收

- [x] 保留 `herdr --remote TARGET` 和只读 status。复用兼容服务，缺失时沿用现有安装确认和 fork 来源约束。无合适程序时明确失败。
- [x] 不额外安装服务、脚本、插件、Python、rsync、Git 或 rg。配置与历史留在本机。区分必要运行时、用户保存的文件和可回收暂存，记录首次使用、重连、取消及退出后的文件差异。
- [x] 旧端缺能力只影响单项功能。跨端点、跨会话、目标重建和断线时无误投、误覆盖或重复执行。保留本地插件体验。
- [x] 每期分别记录通过项和未实测环境。P3 仅交付研究结论，不阻塞前期验收。
