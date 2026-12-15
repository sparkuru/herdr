# 本地工作组与显式布局恢复

## 产品边界

保存一个 SSH 目标别名、命名会话、当前标签页的分屏方向、比例、各窗格绝对目录与本机该目标的侧栏偏好。存活的会话拥有终端进程、活动焦点和 Agent 状态。打开工作组优先复用该会话，保留现有标签页。默认不写入侧栏，用户可显式选择恢复。创建布局必须单独请求，只能新建标签页并启动默认 shell。用户的 shell 仍可能执行自己的初始化文件。工作组不保存或重放启动命令、环境、凭据、终端文本、内部 ID、Agent、转发或传输。端口与文件任务仍由各自入口显式处理。

## 交互与数据流

- `herdr --remote TARGET [--session SESSION] workgroup save NAME` 用已安装程序的 SavedSshApiBridge 和 layout.export 读取当前活动标签页。使用白名单重建数据，只保存目录与分屏信息。按 target/session 从本机 client-shell 偏好读取侧栏字段，缺失时省略。使用独立版本化 JSON，在本机 Herdr state 目录按安全名称新建，拒绝覆盖已有同名工作组。
- `herdr workgroup show NAME` 离线查看保存的内容和确认目标。读取时重新校验版本、目标、会话、布局深度、叶子数量、比例、目录及字段，文件大小有上限。未知字段或版本不自动升级。
- `herdr workgroup open NAME [--sidebar]` 只读探测已保存的目标和精确会话，离线、服务未启动或版本不兼容时提示用常规 SSH 入口处理。可选恢复侧栏时仅合并指定字段，保留其他本机偏好，随后走原生远程连接流程。重复打开永远不调用 layout.apply。
- `herdr --remote TARGET [--session SESSION] workgroup restore NAME --new-tab` 只允许存档目标和会话匹配。用户明确要求在该会话当前活动工作区中新建标签页。每次显式调用独立生效一次，不隐含在 open 中。对所有目录先用非交互 SSH 的现有有界 POSIX 脚本通路检查，目录按原有 shell_quote 引用。拒绝缺失目录和不支持的目标，不改写源布局。随后通过现有 JSON 方法 layout.apply 发送清理后的布局，tab_id 和 workspace_id 均为空。超时或断线只报告结果未知，禁止自动重发。

## 兼容与限制

src/app/api/layouts.rs 的导出包含 launch_argv，不能直接存储。传入 tab_id 会触发替换，必须始终省略。vendor/portable-pty/src/cmdbuilder.rs 可在目录丢失时改用用户主目录，故恢复前要检查全部目录。检查与创建之间仍可能发生目录变更，旧接口无法原子保证。工作组的目标是指定别名和会话，在执行时使用活动工作区，绝不凭旧窗格 ID 操作。缺少 layout 方法时只报告此项不可用，保持原有 attach 和 status。遵循[远程工作流](../12-15-remote-workflow/design.md)与最小安装研究（本地研究 `12-15-remote-minimal-footprint/design.md`），无新依赖、无目标配置或脚本文件，不修改 Endpoint generation 1 或已有方法定义。删除本地存档不影响远端会话。
