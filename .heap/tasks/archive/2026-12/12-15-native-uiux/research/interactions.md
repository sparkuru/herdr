# 近期交互盘点与入口建议

基线为 3ec1b907。回看 31da2d81 至该提交的桌面工作区、预览、原生迁移与远程工作流，重点为 e4d85317、ea8fbc26、08c4a333、dcd9bd9e、567b6a74。下列为现状和拟议落点，键名用于识别原行为。

| 范围 | 已有操作 | 拟议鼠标入口 |
|---|---|---|
| 活动栏、Files/Git、预览 | 切换、单击展开或预览、固定/跟随、刷新、本地 P 输入路径、c 折叠树、q 返回终端 | 保留直接点击。根目录菜单提供适用的路径设置和折叠，预览沿用原生关闭及焦点反馈 |
| Search | Aa、ab、.* 与 Ctrl+T/W/R，标题折叠、结果定位 | 保留可点击开关及结果，统一选中、禁用和超限提示。编辑键留在输入框 |
| Files 路径 | Paths 或 a，1–4 复制绝对/相对路径、插入原终端 | 文件和目录右键区分复制与插入，标明相对浏览根，插入不提交 |
| 传输发起 | d Save、u Send、U Root、t Tasks、x Cancel 已有底栏点击处理 | 文件右键下载、目录右键上传至此、根目录上传至根。传输列表和当前进度保留明显入口，避免重复铺满底栏 |
| Transfers | r 重试、c 复制、i 插入、x 取消、s 暂存下次拖放 | 记录右键按结果提供操作，取消明确影响队列。暂存模式放面板级，明确区别于持久上传 |
| 批量拖放 | 上下浏览、Enter 确认、Esc 放弃 | 保留拖放，允许点击审阅、确认和取消，显示目标和数量 |
| Actions | A 打开，筛选、选命令、输入参数、预览、Enter 插入、r 后 Y 执行 | 工作区菜单入口，列表可点击，插入和执行分开，执行仍需独立确认 |
| 图片粘贴回执 | Ctrl+Alt+Y 复制、Ctrl+Alt+I 再插入 | 原窗格菜单在回执有效时提供两项，保留应用接管右键的规则，过期不重传 |
| 插件权限与能力降级 | 插件声明及敏感启用确认、Git/rg/图像能力差异 | 核对已有确认、状态和原因提示的一致性，不改变授权或探测 |

## 证据定位
- src/client/remote_browser.rs:592–640、remote_browser/toolbar.rs:12–85、remote_browser/search.rs。行点击会直接激活，右键不能复用激活副作用。
- src/client/remote_browser/transfer.rs:59–76、309，transfer/history.rs:274–312，remote_browser/actions.rs:227–269。
- src/client/shell/context_menu.rs、src/client/shell/mouse.rs:1874，src/client/clipboard_images.rs。
- docs/next/website/src/content/docs/persistence-remote.mdx:57–107、155–189。ports 和 workgroup 是 CLI，status 是只读诊断。SSH-only 为研究项。以上不新增 TUI。
- 对照归档 12-15-workspace-native、12-15-remote-workflow 与 567b6a74。原 Python Files/Search 已于 6f045e80 移除，不恢复旧实现。
