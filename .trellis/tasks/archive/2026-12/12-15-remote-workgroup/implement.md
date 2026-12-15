# 实施与验收

1. Master 管理 src/main.rs、src/remote.rs、src/remote/args.rs 的 workgroup 路由和帮助，传入显式目标与剩余参数。忽略无效参数、错配会话或传入冲突目标会产生误操作风险，解析失败必须在接入前终止。
2. src/remote/workgroup.rs 实施本机版本化存储、结构化目录与分屏白名单、只读 show、显式 save / open / restore。复用 SavedSshEndpoint 校验、SavedSshApiBridge、remote_status、run_remote 及 JSON API 限时调用。src/remote/attach.rs 仅对兄弟模块开放已有 sh_output。恢复前逐一校验 POSIX 目录，目标、会话、路径与布局都不可从未知环境自动替换。不得保存 API 原始响应或重试写请求。
3. src/client/shell/preferences.rs 提供仅涉及侧栏的读写，必要时于 src/client/shell.rs 与 src/client/mod.rs 转出。合并本机偏好时区分缺失与读取失败，保留无关字段。补充 docs/next 中英文示例和恢复边界。
4. 定向验证旧清单与坏版本、错误目标、名称穿越、损坏 JSON、注入式目录、未知字段、重复保存、命令和环境剥离、空 ID 的新标签请求、侧栏合并及丢失目录。保留 layout_export_returns_portable_tree、layout_apply_replaces_tab_with_requested_tree 和 layout_apply_rejects_invalid_deep_leaf_without_creating_tab 作为已发布布局行为基线。
5. Master 在 lab-aio 隔离会话中准备有空格及 Unicode 的分屏目录。保存后连续打开两次，核对标签数与已有进程。验证默认不修改侧栏、显式恢复、目标离线、旧服务、目录删除、断线不重试，再单独恢复到新标签。核对原标签和 Agent 原样保留、目标文件差异、终端可用性和本机档案。只清理本次测试数据，记录未实测环境。

## 2026-12-15 验收

真实 SSH 保存、查看、两次 open 均复用原标签，缺目录拒绝恢复。显式 restore --new-tab 创建 w1:t2，重复 save 与离线目标失败。旧版支持 layout 时可保存。工作组仅写客户端状态，侧栏合并保留未知字段，恢复只新建默认 shell。无命令、Agent 或转发重放。未验证 Windows。
