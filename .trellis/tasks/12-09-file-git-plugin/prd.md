# 阶段 2：文件树与 Git 状态插件

## 目标

通过阶段 1 的右侧插件宿主提供默认文件树和参考 VS Code 侧栏的只读 Git 状态，验证真实插件与 Herdr 工作区的结合。

## 需求

- 右栏默认显示文件树，允许浏览、展开和折叠目录，包含用户参考截图中可见的点文件及被 Git 忽略目录；按需加载目录，避免递归扫描整个工作区。
- 每个 Space 的 pin 目录优先；未 pin 时使用该 Space 当前 Tab 中按未缩放布局排列的首个 Pane 的当前目录，不自动上溯 Git 根目录。切换 Tab、移动或交换 Pane、关闭首个 Pane 或其目录变化时重新判断；切换 Space 时使用目标 Space 的规则。
- 提供 pin / unpin；pin 在该 Space 内覆盖 Pane 规则。在 Herdr 能恢复同一 Space 时，pin 随现有会话和插件状态机制恢复，不同会话及 Space 不得错误共享。
- 文件树显示基本文件变更标记，用户可查看类似 VS Code 侧栏的只读变更列表，区分已暂存和工作区中的变更；Git 信息根据实际选中的目录所属仓库计算。
- 右栏可见时自动反映文件和 Git 状态变化；文件树标题栏提供参考用户截图的刷新图标，可手动刷新文件树和 Git 状态。
- 插件向阶段 3 提供所选文件上下文；实际预览由阶段 3 实现。首轮仅支持本地工作区。

## 验收标准

- [ ] 打开右栏默认显示文件树；目录可按需展开，点文件及被忽略目录按默认规则可见，空目录和权限错误有明确反馈。
- [ ] 未 pin 时遵循当前 Tab 的首个布局 Pane；Tab 切换、Pane 移动或交换、缩放和 Herdr 已识别的目录变化均按规则更新。
- [ ] pin 覆盖当前 Space 的 Pane 规则，unpin 恢复该规则；Space 切换与会话恢复后不会把其他 Space 或会话的 pin 错配过来。
- [ ] Agent 在后台新增、修改或删除文件后，可见右栏自动更新；标题栏刷新图标能手动刷新文件树及 Git 状态。
- [ ] 在普通仓库、worktree、pin 指向另一仓库及非 Git 目录中显示正确状态；Git 不可用不会阻止文件浏览。
- [ ] 异步读取、切换 Space / Tab / pin 或快速刷新时，旧目录的结果不能覆盖当前目录。
- [ ] 鼠标、键盘、窗口尺寸变化和本地文件选择符合项目终端交互习惯。

## 前置条件与范围外

- 依赖 12-09-docked-plugin-host；阶段 3 12-09-central-file-preview 消费本插件的文件选择结果。
- 不包含文件创建、删除、移动、编辑，或 Git 暂存、提交、推送等写操作；不以 Git 根目录重置文件树。
- 远程文件和 Git、完整 Git 客户端及完整文件管理器均留待后续。
- 保持 planning 状态，等待总方案评审后再启动实施。

## 现状依据

- 客户端投影包含每 Pane 的 cwd，Tab 的布局树可提供首个叶子：src/server/client_shell.rs:124，src/app/api/layouts.rs:283。
- Herdr 现有 Git 刷新以 Space 身份目录为基础，仅覆盖分支及 ahead / behind，不能代替所选目录的逐文件状态：src/app/git_refresh.rs:196，src/workspace/git/status.rs:16。
- VS Code 对变更和已暂存变更分组可作为展示参考：[VS Code 官方说明](https://code.visualstudio.com/docs/sourcecontrol/quickstart#_step-2-make-changes-and-review)。
