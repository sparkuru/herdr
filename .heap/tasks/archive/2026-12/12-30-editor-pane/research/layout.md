# P1 布局可行性复审

基于 f9d79eaa 的静态追踪。尚未运行原生双终端实验、构建或测试。A1 和 A5 所需的任意嵌套与客户端隔离不能仅靠现有客户端整块尺寸通知实现，触发 design.md 中的复审门槛。

## 几何反例

设上下两个终端 A、B 各占 120 列。用户把文件拖到 A 的中央。A 与编辑器应各分得约 60 列，B 仍有 120 列。现状给服务器 60 列会同时缩窄 B，给 120 列会使 A 仍按 120 列换行。改变上下切分比例只能影响高度。裁切 A 会遗漏右侧内容、光标和图形。占位 PTY 会污染共享拓扑。只在外层对整个 Tab 分屏能正确通知尺寸，但无法覆盖这个例子。

## 证据

- src/client/shell/state.rs:1694 的 surface_size 只返回 pane_surface 的宽高。src/protocol/wire.rs:52,570 的 ClientShellResize 只携带一个 ClientSurfaceSize、单元格像素尺寸和鼠标模式。
- src/server/headless/client_views.rs:604–650 的 resize_shell_tab_geometry_to_target 用一个 Rect 调用 resize_tab_surface 或 compute_tab_surface_for。单客户端时会遍历所有工作区的 Tab。多客户端的 tab_geometry_controllers 在同文件 672–771 管理同一 Tab 的尺寸权，PTY 仍共享。
- src/ui/tab_surface.rs:52–117 将共享 tab.layout 和 zoomed 映射为分割线和终端位置。src/server/client_shell.rs:297–314,452–462,498 由同一布局生成单个含超链接的 FrameData 与图形场景。src/protocol/wire.rs:1090,1268 的 panes/splits 描述服务器输出，不能作为客户端输入。src/server/headless/render.rs:572 还有重新计算几何的路径。

## 建议方案（待评审）

通过新增可协商的 endpoint 方法表达每连接、每 Tab 的终端矩形投影。只传稳定终端 Pane 引用、目标 Tab、来源代次、预期拓扑版本和矩形。保留编辑器路径、标签、草稿与分割树在本地。服务器校验身份、重复、越界、重叠、最小尺寸、过期以及客户端所有权。允许编辑器区域留空。共用同一投影计算 PTY、完整帧和增量、命中、光标与图形。确认收到对应投影后才接受新布局的鼠标输入。断开、切换及拓扑变更时清除过期投影并触发重绘。不得扩展冻结 codec。

同一个 PTY 同时只能有一种实际尺寸。沿用现有 Tab 尺寸控制权，旁观者不得通过分屏抢夺控制权。若要求两端同一 PTY 同时按不同尺寸独立重排，须另行决策。旧端保留全屏，能保证真实几何时才提供整区外部分屏，显式说明不能在指定终端旁嵌套。该降级不计为完成新版 A1。

验收先用上下 A/B 加 A 右侧 Editor，记录两端 stty size、长行换行、鼠标、光标及 Kitty 图形边界。再覆盖双客户端控制权切换、关闭恢复、隐藏 Tab、旧端拒绝和迟到的尺寸响应。
