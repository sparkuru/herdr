# 执行与验证计划

同一客户端任务分阶段验收，共用菜单路由和焦点规则。

1. 记录原生控件及现有交互基线。先核对 context_menus_capture_stable_targets_and_route_actions、context_menu_keyboard_and_outside_click_are_client_owned 和 remote_workspace_transfer_download_requires_finish_and_never_overwrites。按 AGENTS.md 对跨输入与渲染改动做风险评审。
2. 固化原生规范并更新共享索引及两份任务上下文。统一活动栏、工具栏和预览控件，核对宽窄、主题、悬停与键盘焦点。
3. 依赖第 2 步的命中规则，接入原生菜单和文件动作。验证右键不激活、滚动或换端后目标失效、关闭不穿透。
4. 复用第 3 步的路由，逐项接入传输、拖放、Actions 和图片回执。核对未知结果、失效回执、取消队列、二次确认、原快捷键及终端透传。
5. 按盘点逐行记录通过、未实测或不适用，核对插件授权和降级反馈，更新 docs/next 对应说明。

## 检查
- 实施前确认最终规划获批并验证上下文。构建测试先执行 `ssh -o BatchMode=yes -o ConnectTimeout=5 lab-aio true`，在匹配本地改动的隔离目录使用 Linux amd64。
- 分阶段按改动运行 `just test-one context_menu`、`just test-one remote_workspace_transfer`，为目标错投、重复执行等未覆盖风险补行为测试。涉及共享模块时运行 `just ci`。扩大热路径时运行 `just bench-render-scale`，记录 1 与至少 15 个窗格差异。
- 使用新版原生 CLI 和两端 repo/plain 样例，对比本地原生、SSH 和本地插件边界。记录主机、构建来源、版本、服务能力、切换前后截图和实际验证范围。保留已有安装和服务。
