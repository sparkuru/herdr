# 工作安排
基线 b9a44043。先审查再按模块委派，分离 UI、CLI、布局和事务。保护 sidebar、close_workspace、api_pane_move、live_handoff、agent_pool、handoff_takeover、端点冻结、恢复及焦点测试。共享模块变更执行远端 just check 和相关渲染基准。最终归档记录实测和限制。

## 执行分工

主会话负责决策、远端构建与验收、提交和归档。catrice 任务 org1227 的作业使用 Codex gpt-6.3-astra medium，以下为作业名后缀。

- side、drag、menus 负责侧栏、鼠标与菜单。prefs 负责多个客户端的偏好合并与身份映射。
- ids、metadata 负责短标识、交互选择和后台来源。local、movecli、group 分别负责同会话移动、CLI 和跨会话事务。files 负责原生 Files 与 Git 的聚焦目录。
- probe、native 负责隔离的原生界面和 CLI 探针。docs 负责三语使用文档。
- reviewgroup、reviewui 独立审查事务和客户端集成。复核范围包含服务身份更换、后台成员重新挂载、部分宿主换代退出、目录同步失败、隐藏映射以及分屏根目录。
