# 菜单与拖动分工

拖动跨 WS 和挂载可直接调用以下 ClientShellState 方法，均为 pub(super)，返回是否排队。调用者先用按下时的 endpoint、boot、generation、sidebar_item_current 和落点核对手势。目标为当前端点上的完整 workspace_id，移动时 "new" 表示新建。取消或空白不调用。保留 active_endpoint_id，禁止用其他端点的行 ID 操作当前端点。

- relocate_pane(&mut self, pane_id: &str, workspace_id: &str, outcome: &mut ClientShellInput) -> bool
- relocate_tab(&mut self, tab_id: &str, workspace_id: &str, outcome: &mut ClientShellInput) -> bool
- attach_background(&mut self, terminal_id: &str, workspace_id: &str, outcome: &mut ClientShellInput) -> bool

已有 sidebar_menu 的 Sidebar/Pool 构造保持不变。菜单负责在鼠标分派后绑定实际来源、加入动作。使用现有 pane.get 读完整 ID，给该只读方法新增 client-shell 准入和独立形状断言。跨会话调用 cli::organization，后台终端移出也需要 move_to 接受池成员。

## 主会话核对

- 已接入 cli::organization::boot_id、sessions、workspaces、pool、move_to、import_background。跨会话仅对标准本地来源开放。选择现有目标后再选 WS 或新 WS。新会话用命名输入框。复制接管命令要选另一运行中会话及其已有 WS，使用完整终端 ID。成功回执给出在独立终端打开目标会话的命令。隐藏进度不撤销已提交的移动。
- 详情以 foreground_cwd 优先，缺失回退 cwd。项目优先用终端 project token，否则明确标成 Project (CWD)，工作区 Git 仓库另列。没有把工作区名称当成终端的项目。
- 在 lab-aio /opt 统一格式化后建议关注 context_menu、agent_pool_menu、sidebar_sections、movement、advertised_client_shell、close_pane、close_tab、workspace_navigation。覆盖真实本地和 SSH 入口、窄窗口及大量背景成员、跨会话导入/移出和新会话创建、目标重启、接管后输入及文件树跟随。菜单代理只完成源码审阅和测试编写，未运行构建、格式化、测试或远端操作。
