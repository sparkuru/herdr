# 统一 Herdr 原生 UI/UX 与工作区鼠标操作

## 目标
沿用 Herdr 原有桌面 TUI 的视觉和操作习惯。用户能看出当前视图、焦点和可点击区域，无需记忆快捷键即可发现并操作文件、传输、收藏命令和图片路径。

## 依据
[用户标注截图](reference.png)中，顶部 main / beauty / ws 页签和 Spaces 下方的 + 按钮提供原生参照。重点对照左侧 HERDR / WORKSPACE / SEARCH 与 Files / Git 的选中底色、括号、边线、间距及点击范围。截图颜色随主题变化，不固化像素或色值。

原生菜单见 src/client/shell/context_menu.rs 和 mouse.rs:1874。远程 Files 已有 d Save 提示和 d 键处理，见 src/client/remote_browser/transfer.rs:68、127 和 remote_browser.rs:615。上传 u/U 和取消 x 另有语义，见 docs/next/website/src/content/docs/persistence-remote.mdx:69。

## 需求与验收
- [x] 保留已有快捷键和作用域，弱化常驻键位提示。提供可读的操作名称，必要时在菜单内显示辅助键位。鼠标与键盘触发同一动作并遵守同一确认条件。
- [x] 对照原生页签和按钮，统一同类控件的普通、悬停、选中、聚焦和不可用表现。对比切换前后截图，验证悬停离开后选中态恢复，多个侧栏同时打开仍可辨认。窄窗口下点击范围与显示一致。
- [x] 将原生 UI/UX 规范写入 .trellis/spec/trellis-plus/ 并从 index.md 链接。记录原生参照、主题色语义、控件状态、鼠标命中、菜单定位、关闭与焦点恢复规则，附截图对照和可复查的验收步骤。
- [x] 按[近期交互盘点](research/interactions.md)逐行核对本地和 SSH 原生界面。每项记录实际入口、适用条件及验证结果。对象操作优先复用右键菜单，视图切换、搜索开关和进度保留直接点击，避免把全部功能塞进同一个菜单。
- [x] Files 文件、目录和根目录分别提供适用的路径、下载、上传、固定和折叠操作。先选 A 再右键 B 仅处理 B，不触发预览或展开。Esc、点外部关闭并恢复焦点，边缘菜单不越界。
- [x] 鼠标可打开传输列表、审阅批量拖放、选择暂存、确认或取消、操作历史记录。区分持久上传与临时暂存、当前与排队任务。禁止覆盖，未知结果不可重试。
- [x] 收藏命令可用鼠标选择和预览，插入不提交，执行保留独立确认。原窗格可复制或再次插入有效图片暂存路径，不重复上传。切换目标、断线、过期或缺能力时不得误投。
- [x] 本地和远程核对 Git、搜索、预览、插件权限确认和降级提示。保留终端右键透传、文本编辑、导航和原有确认保护。同步操作提示及未发布文档。

## 范围外
不新增端口转发、Workgroup 或 status 的图形入口，不实现 SSH-only。不修改协议、传输语义、服务端能力、第三方插件内部界面或全局主题。


## Desktop review follow-up

- [x] Give inactive native tabs the Files/Git hover treatment and preserve the selected tab.
- [x] Use a predictable cell width for the bottom launcher across Konsole and other terminal fonts.
- [x] Align the Spaces add control with the one-row tab add control and preserve its mouse target.

## Transfer panel acceptance

Keep Transfers reachable after opening an empty folder. Remove the standalone Paths footer and mixed menu numbering. Offer direct path actions and a named target in the root submenu. Show hover on transfer buttons. Default to a collapsed panel that expands below Files with a draggable divider.

## Search header and input

Move the three mode controls to the right edge of the title, preserving options, capabilities and shortcuts. Align Search · scope with the rounded field. Truncate by cell width and underline only ab. Reuse the activity search glyph and put the idle placeholder inside the field. Keep the input full width and the original result capacity. Verify short and narrow panels, Unicode cursor placement, hover, toggle and result navigation.

## Upload drag and drop

Handle terminal paste separators and shell quoting in an empty local upload field. Keep typed paths literal. Accept a drop in focused Transfers with explicit review of the root destination. Preserve selected-folder uploads in Files. Distinguish local source failures from remote responses and use a scrollable Review list without pagination.

## Transfer task list

Show active, queued and recent tasks in one scrollable list. Share hit rectangles for pointer and keyboard selection. Present sampled progress and remaining time only while applicable. Offer Upload and Stage in an empty panel according to capabilities. Keep explicit batch review. Refresh successful upload destinations after a batch, preserving visible selection where possible. No new protocol operations, deletion or pause.

## Inline transfer workflow

Keep uploads, refresh, error inspection and retries accessible by mouse. Do not introduce new letter bindings or key hints. Preserve existing shortcuts for compatibility. Use an inline path input and isolate it from shell bindings. Refresh asynchronously, keep old rows during requests and retain recent history and scroll position. Group only consecutive failures with the same source, target and reason. Provide full details and a wrapping action footer.


## 归档验收范围

用户确认按已实现的客户端范围收尾，保留手工验收限制。以上勾选记录已交付的交互及自动化覆盖，逐项实测范围见 [verification.md](verification.md)。最新版本支持在 Upload 内一次或分次拖入文件后进入 Review，Clear 仅清空已结束的记录。未新增远端文件删除、重命名或服务端能力。
