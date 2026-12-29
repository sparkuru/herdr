# M4 单会话 API

分别检查当前 endpoint 的 methods 中是否有目标方法。两项均为可选 JSON API，支持公共 socket 和 client shell。缺少时禁用对应操作。原 tab.move 仍为排序，pane.move 原样保留。跨 Session 不使用本接口。

| 方法 | Rust | params 示例 |
|---|---|---|
| tab.move.v1 | Method::TabMoveV1(TabMoveV1Params) | `{"tab_id":"w1:t2","workspace_id":"w2"}` |
| pane.relocate.v1 | Method::PaneRelocate(PaneRelocateParams) | `{"pane_id":"w1:p3","workspace_id":"new"}` |

两字段均为必填字符串。workspace_id 是目标当前公开 ID 或字面值 "new"。使用当前规范公开源 ID，拒绝位置及历史别名。客户端应核对同一连接、boot、来源和目标仍有效。整 Tab 保留分屏、缩放、名称和 Tab 内焦点。单 Pane 作为独立 Tab，沿用源 Tab 自定义名。均追加到末尾并聚焦。原 WS 取消，空白处不发请求。

成功示例 `{"id":"r","result":{"type":"relocated","changed":true,"workspace_id":"w2","tab_id":"w2:t3","pane_id":"w2:p4"}}`。Rust ResponseResult::Relocated。pane_id 是移动后焦点 Pane。原 WS 返回 changed=false 和源 WS、Tab、所选 Pane（整 Tab 为其焦点），不改变焦点。成员 ID 映射见 pane.moved 事件。失效返回 pane_not_found、tab_not_found、workspace_not_found 或 relocation_failed。未知结果勿自动重试。

最终实现还会在成功回执的可选 `pane_ids` 中传回原公开 ID 到新公开 ID 的映射，供客户端迁移每个分屏的显式隐藏偏好。没有映射时不按序号推断。

## 主会话验证

合入所有新方法后，在 lab-aio 隔离构建目录中用 `HERDR_UPDATE_API_SCHEMA=1 just test-one generated_protocol_schema_artifact_is_current` 生成并取回 `docs/next/api/herdr-api.schema.json`。保留旧 endpoint fixture。建议检查 relocation_、api_pane_move、public_pane_move、advertised_client_shell、operation_ui_impact、workspace_state_key 和共享模块 just check。实机验证 PID、TTY、cwd、环境、回调、单次输入及文件面板跟随。子代理未运行编译、测试、格式化或远端操作。
