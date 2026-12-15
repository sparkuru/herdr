# 内置 Rust Workspace 与本地远程体验统一

采用方案 B。以本地 Files 插件已验收的视觉和操作为基线，逐步迁移到内置 Rust 工作区。客户端共用视图，文件所在端处理数据。第三方插件宿主继续保留。

| 推荐顺序 | 子任务 | 交付 |
|---|---|---|
| 1 | [extension-capability-status](../12-15-extension-capability-status/prd.md) | 能力判定、只读状态树和 JSON 兼容 |
| 2 | [workspace-local-remote-parity](../12-15-workspace-local-remote-parity/prd.md) | 修复首次 Search，统一工具栏、搜索和预览交互，逐步切换默认实现 |
| 3 | [workspace-capability-fallback](../12-15-workspace-capability-fallback/prd.md) | 无 rg 时的原生受限搜索与降级提示 |
| 4 | [kitty-graphics-compatibility](../12-15-kitty-graphics-compatibility/prd.md) | 验证本地直连终端图像能力，反馈给预览和状态展示 |

## 集成验收

- [x] 在没有 Python 的本机与远端，基本浏览和文本阅读仍可用。首连无需先点 WORKSPACE 即可使用已确认的 Search。
- [x] 以同一示例内容对比工具栏、焦点、固定、搜索选项与结果定位。能力差异能在 status 查到原因。
- [x] 已安装插件和用户配置保留，默认切换前验证回退。旧服务保留终端与概览。
- [x] 依照[跨任务边界](design.md)与[另一条工作流](../12-15-remote-workflow/prd.md)联合验收。两条线均不自动安装外部工具。
