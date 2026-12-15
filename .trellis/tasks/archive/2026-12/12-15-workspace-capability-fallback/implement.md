# 实施与验收

1. 核对上游子任务最终能力模型和协商名称。保护 workspace_files_reject_invalid_paths_and_cancel_before_io、workspace_files_refuse_links_even_after_directory_was_listed、workspace_files_scope_git_changes_and_literal_search_to_current_directory、remote_search_edits_coalesce_and_context_change_clears_results 和旧服务状态断言。检查 generation 1 编解码、方法形状和旧查询语义。
2. 在文件所在端区分工具缺失、不可执行、探测失败和运行中失败。新增独立能力、可选服务事实和受限查询。覆盖旧端缺字段、同主机不同服务、取消、无结果、非法表达式和超时。通过请求或调用计数验证临时错误不触发第二次扫描。
3. 仅在受限 worker 中实现遍历与匹配。使用小预算夹具覆盖深度、目录数、项数、文件长度、总读取量、结果数和输出字节上下界。验证固定排除、忽略文件差异、链接替换、二进制、无权限、Unicode、长行、CRLF、首末行和匹配行打开。验证中途取消及过期结果丢弃。
4. 复用共享界面、菜单和状态原因，验证缺 rg、不可执行 rg、有 rg 但出错、无 Git、无 Python、工具全部缺失和旧端矩阵。确认文本和目录始终可用，受限选项无法通过鼠标或按键发送，无引擎时入口隐藏，断线重连重新协商。
5. 主会话统一在 lab-aio Linux x86_64 运行 just test-one workspace_files、remote_search、remote_status 和 endpoint 相关过滤器及共享代码的 Linux 全量检查。隔离测试使用受控工具路径，不能修改正常主机的安装。用原生 CLI 本地和 SSH 对照 repo、plain、RemoteDemo、终端输入、status 文本与 JSON。记录版本、引擎、限制提示、失败行为和新增文件，分开报告自动化与真实环境证据。
6. 同步 docs/next 和架构契约。若预算、兼容性或搜索范围提示不达标，先停止宣告内置能力，保留已验收的浏览和 rg 功能。

## 2026-12-15 验收

在隔离环境临时移走 git、rg、python3，分别运行 Local 和真实 OpenSSH 客户端。两端 status 均保留 Files、文本和受限搜索，Git 标明缺失。首次 SEARCH 输入 RemoteDemo 均命中五个文件，包括中文空格名，选项隐藏。恢复工具后新会话出现三个选项。workspace_files_literal 系列覆盖遍历与文本边界。没有向目标写入索引或安装工具。
