# 路径操作实施和验收

1. 保护 `workspace_files_pins_and_tokens_are_scoped_to_the_space`、`remote_workspace` 和冻结代际测试。先增加相同 Space、同目录、同名重建及同一终端原位替换运行实例的拒绝用例。与 Workspace 开发者串行协调 `remote_browser.rs` 与 `file_connection.rs`。
2. 在 `src/pane.rs` 暴露最小运行身份比较，在 `src/server/headless/files.rs` 增强根绑定与入队校验。通过 `src/protocol/files.rs` 和 `src/protocol/endpoint.rs` 加入可协商动作与回执，保留已有值和冻结夹具。覆盖无效根、控制字符、空格、引号、中文、队列拒绝和断线。
3. 在浏览器接入选择、键鼠操作、取消和局部提示。连接层仅接受当前目标对应的结果。确认 ESC、切换主机、关闭、刷新、旧服务、迟到回复、同批输入均不会误投或重复执行。更新 docs/next 用户说明。
4. 由主会话在 lab-aio 隔离目录执行 Linux x86_64 定向检查 `just test-one workspace_files`、`just test-one remote_workspace`，按共享模块规则执行完整 Linux 检查。核对格式、diff、能力列表及冻结协议。失败时仅关闭新增动作，保留旧端浏览和正常终端输入。
5. 使用原生 CLI 查询两端版本与 status，在 repo 和 plain 用真实 SSH 检查复制原值和插入字节，确认未回车、未执行、切换焦点及同名重建不误投。对照首次连接、重连、操作后和退出的目标文件差异，区分既有服务写入，记录缺 Git、rg 和旧服务实测范围。

## 2026-12-15 验收

真实 SSH 的 repo 及 plain 分别插入带引号的 README.md 和 notes.txt 绝对路径。无自动回车、目标文件或依赖。workspace_files_path_binds_runtime_and_queues_one_quoted_argument 拒绝同名替换实例、控制字符和失效接收端。连接身份改变清理待复制选择。缺 files.path.v1 时不显示动作。
