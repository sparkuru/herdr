# 0050.03 Files 勾选与范围多选

[父任务](../12-21-workspace-transfer-continuity/prd.md) · 前置子任务编号为 01。

## 目标

按来源保存选择和锚点，实现 Ctrl、Shift 点击与失效回收。

## 验收

执行父 PRD 两项 P2。与 02 联测同根不同面板、重载、分页、反向范围、拖放及后台完成刷新，已确认批次不随勾选改变。

遵循父任务的[设计约束](../12-21-workspace-transfer-continuity/design.md)和[联合验证计划](../12-21-workspace-transfer-continuity/implement.md)。完成时记录构建来源、操作、观察结果和未测范围。

## 待讨论的扩展（仅规划，未纳入已确认验收）

用户希望探索本地 Files 显示与远端一致的选择框，以及多选后拖入 CLI 形成文件引用。当前 remote_browser.rs 的选择列依赖 can_mark_downloads()。考虑分离通用选择与下载权限，沿用单项 Copy path、Insert path 的交互。
用户已确认拖入格式。单选和多选拖入普通 shell 或 Agent CLI 时统一插入绝对路径，不检测 CLI 类型，不添加 @ 前缀，不根据工作目录转换为相对路径。建议按文件树顺序插入，保留含空格路径的边界，不自动回车。不得将路径插入误作上传、下载或执行。跨主机行为另行讨论。保留拖到 Transfers 的原语义。用户明确开始前不实施。
