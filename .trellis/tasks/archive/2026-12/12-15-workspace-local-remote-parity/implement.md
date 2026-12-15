# 实施与验收

1. 记录当前构建、启动模式和服务身份。对比空偏好、已保存布局，先不打开 WORKSPACE，记录 SEARCH 是否出现及请求顺序。评审跨协议、状态投影和宿主切换风险，先保护 remote_workspace_files_negotiate_without_launching_a_plugin、remote_search_edits_coalesce_and_context_change_clears_results、activity_search_switches_in_place_without_leaking_queries_to_the_console、switching_surfaces_retires_the_old_instance_and_superseded_open、workspace_files_pins_and_tokens_are_scoped_to_the_space。
2. 分离能力确认与目录扫描，覆盖首连、隐藏零扫描、首次按键、切目录、超时、重连旧应答、旧服务和中途隐藏。与 status 共用能力判定，Git 的目录限制仅在 UI 附加。
3. 对照 Python 工具栏实现共享布局、选中样式、Git 双状态、焦点和输入。检查宽度 4、9、10、15、16 及正常宽度，主题、Unicode、短窗口、点击边界和空白。验证固定、跨 Tab、取消固定和不同会话的 Space 隔离。保留路径动作的原始选择与目标校验。
4. 协商搜索选项并实现端点执行、分组和预览定位。验证大小写、全词、正则错误、首个匹配高亮、长行、多字节、空结果、截断、旧端只发原始查询。检查快速输入、滚动、折叠、切换和取消。冻结编解码与方法夹具保持原样。
5. 验证原生候选和本地插件回退，包含无 Python、显式插件、第三方宿主、图片替换、焦点恢复、旧端概览。核对 paths、download、upload 中已经交付的操作后再切换本地默认值。出现冲突时保留原选择路径并记录具体缺口。
6. 由主会话在 lab-aio 独立 Linux x86_64 工作区按变更运行 just test-one remote_workspace、remote_search、workspace_files、activity_bar_、file_preview、terminal_host 和 endpoint 相关过滤器。执行 python3 -B -m unittest discover -s tests/file_plugin 对照与共享模块的 Linux 全量检查。若扩大按 Pane 执行的工作，固定几何比较 1 与 15 Pane 的 just bench-render-scale。
7. 在独立终端用原生 CLI 本地和真实 SSH 录制对照，先验证默认入口，再进入各自 repo、plain，检查 README.md、三类 Git 变更、RemoteDemo 和不同宽度。另用隔离会话复现空偏好、慢回复、断线恢复及缺工具。分别记录两端版本、操作、观察、未测组合和残留。更新 docs/next 与架构规范。

## 2026-12-15 验收

在 lab-aio 用相同样例验证 Local 与隔离 OpenSSH。早期构建在切目录后首选 SEARCH 偶尔回到 Files，输入中的 t 因而触发 Transfers。换根时废弃旧修订、选项之外的旧结果、目录和未投递动作，保留当前搜索编辑器。端点与焦点变化仍完全重置。最终客户端及正常 PATH 选中的服务端哈希都以 e3f53845 开头。五个独立空偏好会话在 cd repo 后约 0.8 秒直接点击 SEARCH，五次均得到 5 个文件。点击 README.md 匹配定位到第 2 行。另核对已保存偏好、Git 的已暂存、未暂存与未跟踪项、130×36 和 81×24 布局、断开重连、无工具与旧端。保留原生与插件入口选择测试、按键和固定目录测试。实测范围及 CoW 限制见父任务。

最终版本在隔离配置中显式链接 examples/plugins/files。终端实际运行 python3 -B ./files.py 和 ./search.py，工具栏与搜索正常，RemoteDemo 命中五个文件。无插件配置使用 Rust，未向 SSH 用户分发插件。
