# 高风险实现计划与模块接口

先读 ../12-28-backlog-scope/review.md 和父任务 PRD。多人并行，各自创建所分文件，依照这里的契约实现，不必等待其他模块出现。各自模块加关键行为测试。MA 做最后整合。禁用用户真实服务。Rust 接口以下均 pub(crate)，字段同样。函数若无说明在 ClientShellState 上。不更改冻结 wire.rs。用户批准十项批次，MA 已认领 implement。不要修改 Heap。依赖下列职责名，作业名均带 herdr1229- 前缀。

1. identity 负责 src/workspace*、src/persist* 及所有 Tab 与 TabSnapshot 初始化、恢复、跨 Workspace 移动（若其他文件也需加字段仅改单个初始化位置）。Tab 新增 note_id: [u64;2]，随机唯一，持久化可选向后兼容，移动保留。W 使用已有 state_identity.key。
2. store 负责 src/protocol/files.rs、src/protocol/files/notes.rs、src/protocol/endpoint.rs、src/server/headless/files.rs 及其新 notes 子模块。仅新增可协商 JSON 能力，不扩展冻结编码。files::Action::Notes(notes::Command), files::Payload::Notes(notes::Reply)。crate::protocol::files::notes 模块定义 CAPABILITY: &str = "notes.v1"; MAX_TEXT: usize = 64*1024; 全部类型 Clone Debug PartialEq Eq Serialize Deserialize，Scope 另 Hash。命令传当前公开 ID，服务端复核，解析为独立稳定 key。版本和 key 防串写。请求不要受文件浏览器打开状态影响。正文上限64KiB，序列化消息检查 files::LIMIT，必要时 notes 独立上限。按请求串行操作、原子落盘后才成功，无客户端时删除对象可在下次访问对账，保留来源、删除时间，避免暂时缺失误回收。实际目标为对应 Server 数据目录。不在渲染或 PTY 热路径做 IO。测试用独立临时路径。失败通过原 Reply.result Err(String) 回报。
    enum Scope { Global, Workspace(String), Tab(String) }
    struct Note { scope: Scope, key: String, version: u64, text: String }
    struct Trash { id: String, source: String, deleted: u64, text: String }
    enum Command { Read(Scope), Write(Note), Transfer { from: Note, to: Note, start: usize, end: usize, remove: bool }, Trash { index: usize }, Restore { id: String, to: Note }, Delete { id: String }, Insert { pane_id: String, text: String } }
    enum Reply { Current(Note), Pair(Note, Note), Conflict(Note), Trash { item: Option<Trash>, total: usize }, Done }
    Write 成功 Current，Transfer 仅已同步内容，start..end 为 utf8 字节范围，成功 Pair(from,to)，原子复制/移动追加，Restore 成功 Current 追加不覆盖。Insert 复核目标，仅安全单行，不注入回车，禁控制字符，失败供复制。无同名猜测。
3. sync 负责 src/client/shell/notes.rs、src/client/shell/notes/sync.rs 和 src/client/mod.rs。实现客户端数据模型与请求队列、定时发送/接收、冲突、重连、自动/显式保存、回收、手动解决冲突、Endpoint 隔离。依照 terminal_link.rs 和现有 files 通道，单独计时，不能依赖用户继续敲键，旧端显示不可用，断线保留草稿。文件模块 notes.rs 声明 mod view; mod sync; mod files; 以及下列类型，其他 SA 写 view.rs、files.rs。不要改 shell.rs 和 state.rs，layout 作业会接入。使用 self.notes: notes::Panel。Panel 自身按 endpoint 隔离，切换端点不能显示前一个端点的内容。保留文档编辑器及位置，隐藏和关闭不丢失内容。通过下列固定接口供 view 作业访问，其他字段自行扩展。
    #[derive(Default)] struct Panel { visible: bool, focused: bool, zoom: bool, width: u16, ui: view::Ui, files: files::Files, status: String, trash: Option<Trash>, trash_total: usize, conflict: Option<Note>, ... }
    Panel::editor(&mut self, scope: &Scope) -> Option<&mut file_preview::FilePreview>
    Panel::load(&mut self, scope: Scope) // 幂等，未加载排队读取
    Panel::changed(&mut self, scope: &Scope) // 标记并安排防抖保存
    Panel::save(&mut self, scope: &Scope)
    Panel::append(&mut self, scope: Scope, text: String) // 必须等读取成功，末尾追加
    Panel::transfer(&mut self, from: Scope, to: Scope, start: usize, end: usize, remove: bool)
    Panel::request(&mut self, command: Command) // Insert Trash Delete
    Panel::restore(&mut self, id: String, to: Scope)
    Panel::resolve(&mut self, keep_local: bool) // 冲突显式选择
    Panel::bind(&mut self, endpoint: &ClientEndpointId) // 端点切换时隔离，包括 Ui 和 Files
4. markdown 负责 src/client/shell/file_preview.rs 和 file_preview/ 内文件（route.rs 除外）。编辑器共用 Live Preview、点击勾选、列表续写、缩进、只读保护和高亮。为 Panel 提供下列 FilePreview 方法（均 pub(crate)），复用原生文档模型，不能依靠 files.edit 保存随手记。原生 key, paste, mouse, compose, copied 等方法保留供 view 调用。提供全屏 Show in Panel 按钮，触发 file_preview::Intent::Panel（通知 files 作业在 route.rs 处理）。不要改 route.rs。
    FilePreview::note(title: String, text: String) -> Self // 构造可编辑笔记
    FilePreview::note_text(&self) -> &str
    FilePreview::note_selection(&self) -> std::ops::Range<usize>
    FilePreview::toggle_live_preview(&mut self)
    FilePreview::note_replace(&mut self, text: String) // 原地更新并保持有效位置
5. view 负责 src/client/shell/notes/view.rs 和 view/ 子文件。定义 #[derive(Default)] pub(crate) struct Ui，Panel.ui。实现实际面板全部 UI 与交互，包括 G/W/T、按作用域保留位置、分屏合并、拖动缩放、窄窗、保存与复制/安全插入、转移、回收和冲突。layout 负责外层布局和入口。需要在 impl ClientShellState 中提供以下方法。使用当前 endpoint snapshot，调用 self.notes.bind 后再访问，聚焦才吞键。对笔记编辑使用 FilePreview 原生 key/mouse/compose，Intent::Save(_) 转 Panel.save，注意 Ctrl S 可自行拦截。Tab 的作用域 ID 为 snapshot 中 tab_id。对已打开文件显示独立标签，选中时调用 files 的方法。
    fn note_open(&mut self, scope: Scope) // 聚焦并打开
    fn note_draw(&mut self, frame: &mut FrameData, area: Rect) // 仅面板区域
    fn note_input(&mut self, event: &RawInputEvent, outcome: &mut ClientShellInput) -> bool // 含鼠标
    fn note_select_file(&mut self, index: usize) // 打开后由 files 调
6. layout 负责 src/client/shell.rs、shell/state.rs（增加 self.notes: notes::Panel 和初始化）、初始化位置、composition.rs、input.rs、mouse.rs、context_menu.rs、organization.rs、需要的布局文件和选择菜单。声明 mod notes; 接入 note_draw、note_input、note_open。真实缩小终端而非遮盖。顶部管理入口，Workspace 默认 W、终端默认 T，G 直达，选区追加原文/待办至 G/W/T，保留菜单关闭置底。调用 self.notes.bind(&self.active_endpoint_id) 后 self.notes.append(scope.clone(),text); self.note_open(scope)。路由优先级保留模态和终端焦点，Esc 交给 view。管理入口和窗口调整不要与编辑内容重叠。不改 client/mod.rs。
7. files 负责 src/client/shell/notes/files.rs 和 file_preview/route.rs、Files 浏览器菜单相关文件。提供 #[derive(Default)] pub(crate) struct Files，保留来源和原生编辑器、光标、外部变更检查、显式保存、多文件标签。处理 Intent::Panel。接入 Files Show in Panel。Markdown 通过已打开文件导入与导出，不绕过原生保存。文件切换不丢草稿，不误用其他端点。view 在 ClientShellState 上调用：
    fn note_file_titles(&self) -> Vec<String>
    fn note_file_draw(&mut self, index: usize, frame: &mut FrameData, area: Rect)
    fn note_file_input(&mut self, index: usize, event: &RawInputEvent, outcome: &mut ClientShellInput) -> bool
    fn note_file_close(&mut self, index: usize) -> bool
    fn note_import(&mut self, index: usize, scope: Scope) // 从文件追加
    fn note_export(&mut self, index: usize, scope: Scope) // 追加到文件编辑器，用户显式保存
8. 验证保护现有身份、移动恢复、端点绑定、文档脏状态、输入路由及渲染规模，先专项后共享模块全量 Linux。用户实机体验独立验收。

## 评审后的安全边界，优先于上文

取消 identity 作业，禁止改动 Workspace、Tab、持久身份、快照、恢复和移动代码。store 只在新增的独立笔记数据中使用已有的 WorkspaceStateIdentity.key 与 public_tab_number。不能证明归属的 T 保留在回收区，不猜测。跨 Workspace 移动只考虑被动消费既有成功事件中的精确对应关系，不能影响移动过程。仅允许隔离测试，不对已有安装、服务或真实数据执行操作。

## 实际分工与限制

herdr1229-panelchecks 负责 shell 交互回归，herdr1229-notesdocs 负责三语文档。MA 负责独立检查与远端回归。断线检查新增仅 Panel 有脏稿的覆盖，文件与随手记需分开保护。

自动审批拒绝了持久身份改动，也拒绝了监听移动完成响应后更新笔记归属的替代派工。未改动 Workspace/Tab 身份、移动、快照或移动响应分发。现阶段 T 仅在原 Workspace 内有效，下一次访问时回收失去归属的非空正文，时间为发现时间。跨 Workspace 随行与精确删除时间尚未通过验收。

## 恢复实施

用户随后明确授权在 Tab 移动成功后更新独立笔记持久归属，取代上述迁移暂停状态。herdr1229-tabreview 只读检查，herdr1229-tabnotes 在已有服务端受理点采集原身份和成功结果，仅迁移独立存储，herdr1229-tabdocs 更新三语使用说明。禁止根据同名对象或行号判断。移动响应本身与笔记异步落盘不构成跨存储事务。

全量笔记改用统一调度的提议被自动审批拒绝，不采用。保留现有写入路径。herdr1229-readretry 只处理明确忙碌的读取，herdr1229-movecases 补独立移动回归。

## FIFO 追加授权（取代上文“不采用”）

用户已明确授权重构服务端笔记读写与迁移调度，采用统一 FIFO，并验证并发、失败、重启和数据完整性。独立追加在原任务上，已结束的十项批次不重开。herdr1229-fifo 负责服务端队列和内部单测，herdr1229-fifocases 负责真实受理路径回归，herdr1229-fiforeview 独立审查生命周期。仅操作源码与隔离样本，保持既有笔记存储和版本、原 Tab 移动语义、协议、终端 Insert 不变。保护既有写入在迁移前落盘、紧随读取在迁移后执行，普通请求有界，退出需排空队列。

herdr1229-fifoguard 负责交接预检、直接交接、延迟 Prepare 和正常退出保护及回归。队列按服务器实例延迟启动一个工作线程。普通读写合计最多 32 个在途请求，成功移动的迁移独立计数，按同一 FIFO 排序。正常退出停止受理并排空。保留终端 Insert 的即时行为。

## 预览反馈
用户确认 G/W/T 归属正确。仅修正 Panel 拖动命中、边界对比与工具栏重复、保存反馈一致性，维持焦点和窄屏。MA 远端验证布局、鼠标、状态与回归。

## 补充规划 · 底栏悬停
- [ ] 依据用户截图和 src/client/shell/file_preview/view.rs:745-761，复核嵌入式底栏 active 抢先于 hovered 的分支。Edit / Editing ▾ 平时保留强调色文字，悬停用强调色背景与反色文字，移出恢复。检查 Markdown 语言控件、弹出菜单和不可交互项。
- [ ] 验收窄宽两种布局、独立阅读器、指针进出和焦点恢复，不更改 G/W/T、标签顺序、保存及编辑状态。与 PORTS 同批预览，验证单独记在本任务。
