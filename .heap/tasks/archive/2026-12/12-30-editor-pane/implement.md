# 实施与验收顺序

同一条打开、聚焦和保存链路，按一个任务分阶段集成。开始前核对审批、绑定、工作树、上下文与 normal 测试策略。先用布局、文件授权、交互三个视角交叉评审高风险边界，记录结论。

1. **基线与可行性 A1/A4**。复现 0081 同一路径两视图一边 Saved 36 行、一边 19 行，分别记录外部写入、内部保存和重开。追踪 file_preview/route.rs、notes/files.rs、连接与帧尺寸。先跑通双终端加编辑器的嵌套分屏验证。帧边界不满足 design.md 即暂停评审。
2. **布局 A1**。复用布局操作，验证最大化往返、交换、删除来源、窄屏、多个客户端和多 Tab。保护 Pane/Terminal 身份及鼠标应用，使用 AppState 和 Workspace 的 adversarial identity fixtures 与 assert_invariants_for_test。
3. **文档 A2/A4**。统一打开、标签、草稿和保存回执，再接入可见文件与 Diff 调度。覆盖异步乱序、同名异根、暂存与未暂存、删除、断线、冲突、旧端降级。已有基线 remote_workspace_diff_tracks_group_and_stops_after_replacement、workspace_diff_distinguishes_index_worktree_and_literal_paths。
4. **拖放 A3**。接入中央与外围、标签迁移及批量失败反馈。覆盖宽字符、空格、目录、Esc、过期和 Transfers，保留 workspace_files_path_batch_old_endpoint_and_stale_context_never_fall_back。
5. **收尾 A5**。切换全部入口后移除 Notes 的文件槽，回归 notes_panel、图片清理与保存。同步受影响的 Heap 规范和 docs/next 用户说明。产品 README 另议。

## 验证

主会话在可信远程隔离工作区执行，Linux x86_64。先按变更选用聚焦检查，新增行为用实际命名的测试补齐。共享模块变化时做全量检查。仅规划时不运行产品测试。

```sh
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just test-one remote_workspace_diff
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just test-one workspace_files_path_batch
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just test-one notes_panel
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just bench-render-scale
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just check
```

记录相同几何下 1 与至少 15 个活跃或后台 Pane 的前后开销、隐藏请求数和交互延迟。若涉及协议，验证冻结夹具、方法形状、版本和双客户端隔离。

原生验收前核对构建来源、主机名、两端版本及服务能力。用独立终端的 .local/preview/herdr、本机真实 SSH 配置和默认会话，先 --remote lab-aio status 再连接。两端保留现有 repo 与 plain 内容，检查 README.md、RemoteDemo、暂存/未暂存/未跟踪。按 PRD A1 至 A5 记录实际帧与失败结果，区分本地插件、内置提供者、未运行服务及未验证能力。
