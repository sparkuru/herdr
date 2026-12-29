# M4/M5 TUI 调用约定

`crate::cli::organization` 下均为 pub(crate)，同步阻塞，只在后台线程显式调用。TUI 必须确认活动连接是本机标准 Session，传活动连接的实际名字 active，默认用 "default"，禁止从远程连接调用或把未知名字回退到 default。提交前核对连接、boot、源 ID 和目标仍有效。错误提示用户检查两端，勿自动重试。

```rust
use crate::api::schema::{WorkspaceInfo, PoolMember, PaneInfo};
fn sessions(active: &str) -> Result<Vec<String>, String> // 其他运行中的会话
fn workspaces(name: &str) -> Result<Vec<WorkspaceInfo>, String>
fn pool(name: &str) -> Result<Vec<PoolMember>, String>
enum Source { Terminal(String), Tab(String), Workspace(String) }
fn move_to(active: &str, source: Source, target: &str, create: bool, workspace: Option<String>) -> Result<PaneInfo, String>
fn import_background(active: &str, from: &str, terminal_id: String, workspace: Option<String>) -> Result<PaneInfo, String>
```

Terminal 传完整 term_…，workspace 为 None 新建，Some("w1".into()) 指定现有。create=true 仅用于明确新建命名会话，workspace 传 None。整 WS 移出传 None。import_background 从 from 的后台池接入 active。成功按目标 PaneInfo 刷新。

move_to 的 Source::Terminal 同时接受当前会话已挂载终端与后台池成员。import_background 单独要求来源仍在后台池。活动名字必须和本进程的 HERDR_SESSION（缺省为 default）一致。

可调用 `pub(crate) fn boot_id(name: &str) -> Result<String, String>` 取得指定本机会话与 client-shell snapshot 一致的 boot_id，供菜单后台作业核对已选来源和目标。共享接管函数还会自行检查预检到提交期间两端的 boot 和 socket 文件身份。
