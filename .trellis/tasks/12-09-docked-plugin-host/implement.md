# 实施计划：右侧插件宿主

前置：用户已于 2026-12-11 明确批准阶段 1；只启动本子任务，继承父任务需求、共享规范与 research。实施前完整读取 AGENTS.md 并保护其他并行工作。

## 风险与受保护行为

本阶段跨客户端布局、输入投影、插件终端生命周期及端点合同，按跨核心面和协议的高风险变更审查。新增机制不能改变旧 Pane、会话级 popup、多客户端选择或冻结 endpoint codec 的行为；隐藏右栏也不得无谓触发呈现。修改前以现有特征测试为基线：

- 插件启动上下文、原 popup 的布局中立性和移动后所有权：`plugin_pane_open_uses_plugin_root_title_env_and_target_context`、`plugin_pane_open_popup_is_layout_neutral`、`plugin_pane_record_survives_pane_move`。
- 既有 popup 的输入与释放事件：`popup_owns_keys_text_paste_and_mouse_before_shell_controls`、`pane_mouse_release_survives_popup_open_transition`。
- 客户端视图隔离：`client_shell_tab_focus_changes_only_the_source_connection`。
- 冻结端点：`frozen_generation_one_handshake_decodes`、`frozen_generation_one_snapshot_decodes`、`client_shell_graphics_payload_codec_is_frozen`、`server_endpoint_control_tag_is_frozen`、`client_shell_server_message_tags_are_frozen`、`advertised_client_shell_method_shapes_stay_at_the_v1_contract`。

原有测试只保护已有合同；新增行为及失败路径仍需专门验证。涉及身份或状态重构时使用项目规定的对抗状态和不变量助手；执行跨运行时、协议和布局的风险评审。可能扩大乘法渲染或布局路径，先记录修改前固定几何的 1 / 15 Pane 基线。

1. 分类客户端布局、运行时、协议和焦点边界的风险；列出旧 Pane / popup / 多客户端受保护行为，并为必要场景补充特征测试。若扩大乘法路径，先记录固定几何 1 / 15 Pane 基线。
2. 建立独立右栏布局、宽度 / 显隐 / 偏好与命中路由；确保窄屏、终端 resize 和输入释放保持正确。
3. 复用插件注册和运行时启动逻辑，增加独立于 Tab 的插件资源与每客户端上下文；设计可协商的中性运行时 / endpoint 合同，维持冻结 codec。
4. 提供真实可安装的最小演示插件和使用文档，验证启动、渲染、输入、Space / Tab 切换、隐藏、退出和重连。
5. 运行与变更匹配的聚焦测试、Linux lint、端点合同及原生终端交互；共享模块变化时运行完整 Linux 测试套件。按需复测 1 / 15 Pane 并报告差异；根据实际文档变更运行 docs 合同。
6. 核对验收、旧协议和实际 diff，保留本地 / 旧 endpoint 缺能力时的降级证据；不提交或启动下一阶段，除非获得相应授权。

## 阶段一实施与验证记录（2026-12-11）

已接入独立终端宿主、每客户端生命周期、可选端点控制、公开 JSON API、插件清单与示例；旧 generation-1 核心 codec 未改。实例上下文通过原子替换的私有文件发布，插件的铃声和剪贴板事件只发给实例所属客户端。交互支持面板显隐、宽度、键盘焦点和普通 / 像素鼠标；插件 Kitty 图片暂不支持。CSI 1004 的正常焦点变化按窗口、面板和模态弹窗同步，输入释放先于 focus-out。断连立即移除实例并开始回收进程，临终的输入释放和 focus-out 仅尽力排队，无法保证进程消费；对应限制已写入草稿文档。

下列命令均为 Linux x86_64 的 `hako` 容器，除特别说明均退出 0：

- `./hako just lint`：格式检查和 `cargo clippy --all-targets --locked -- -D warnings` 通过；最后一次运行包含焦点和鼠标模式修复及真实 PTY 测试。
- `./hako env CARGO_PROFILE_TEST_DEBUG=0 CARGO_BUILD_JOBS=1 just test-one terminal_host`：ACK 合同接入后 21/21 通过，包括真实演示插件 PTY 的 focus-in/out、实例隔离、释放顺序、鼠标像素坐标、popup、断连、直接 observe/control、过期 boot、迟到帧及空闲 / 隐藏早退。
- `./hako env CARGO_PROFILE_TEST_DEBUG=0 CARGO_BUILD_JOBS=1 just test-one host_context_ack`：2/2 通过；真实 PTY 覆盖 A→B 时旧 / 未来确认不释放旧画面、等待时输入、超时提示和已消费 render 信号后的确认唤醒；解析器覆盖分片、BEL/ST、DCS、前导零和长度边界。
- `./hako env CARGO_PROFILE_TEST_DEBUG=0 CARGO_BUILD_JOBS=1 just test-one client::shell::tests::dock`：12/12 通过，包括键盘焦点、popup、Kitty 图层、像素鼠标和旧帧。
- 相同 `hako env` 前缀下分别执行 `just test-one terminal_surface_manifest`、`just test-one terminal_surface_changes_after_install_preview_abort_build`、`just test-one terminal_instance`：依次为 2/2、1/1、2/2 通过。
- `./hako env CARGO_PROFILE_TEST_DEBUG=0 CARGO_BUILD_JOBS=1 HERDR_UPDATE_API_SCHEMA=1 just test-one generated_protocol_schema_artifact_is_current`：生成公开 API schema，1/1 通过；随后去掉 `HERDR_UPDATE_API_SCHEMA=1` 以同一命令验证，1/1 通过。公开 schema 此后未更改。
- `./hako env HERDR_UPDATE_API_SCHEMA=1 just test-one generated_protocol_schema_artifact_is_current` 的首次默认测试 profile 构建在 4 GiB 容器限制内被 SIGKILL（exit 101）；降低测试调试信息并使用单作业后通过。这个资源限制不影响上述默认配置的 lint。

可见宿主的 120×40 性能实验以填充的模拟终端模拟每次输出，包含独立终端渲染、完整帧 JSON 和线协议编码、客户端解码与合成，不包含进程启动或上下文文件 I/O。一次运行中，1/15 后台 Space 的总中位数为隐藏 656/675 μs、可见 906/929 μs；1/15 活动 Pane 为隐藏 668/741 μs、可见 905/976 μs。可见相对隐藏增加约 32–38%，约 235–254 μs；服务端阶段约增加 100–114 μs，客户端阶段约增加 130–139 μs。此实验没有单独分离 JSON 和终端渲染耗时；完整帧构造和编解码是新增工作的一部分。行为测试确认无新输出不会重复发帧、隐藏宿主不会因自身输出触发呈现。完整 `just bench-render-scale` 的修改前基线因容器文件系统不支持图像 CoW 失败，核心精确过滤器的修改前结果和限制见 `research/render-baseline.md`；最终核心与可见复测完成后补充结果。

上下文敏感入口现在必须声明 `context_mode = "acknowledged"`，并在完成输出后通过同一 PTY 的版本化 OSC 确认当前 revision；服务端在确认前不发该 revision 的画面，确认状态按实例隔离且使用可合并 render 信号唤醒。未收到确认时显示等待及超时提示，键盘与关闭仍可用。普通无输出程序可显式声明 `context_mode = "independent"`，承诺显示内容不依赖 Space / Tab / Pane / cwd，因而无需等待确认。该合同仍须独立审查和完整 Linux 测试。

## 复审修复后的定向验证（2026-12-11）

复审后补齐了布局事务即时失效、cwd 异步结果的上下文代次、独立宿主进程的 16 个活动 / 回收配额和后台回收、真实 PTY resize 完成后才发布上下文、直接控制期间暂停面板、超限帧错误的慢消费者顺序，以及客户端同批输入的目标顺序与字节 / 展开量边界。公共 `plugin.pane.focus` 和成功打开后实际切换目标的 plugin pane 会同步客户端上下文，后者覆盖 `zoomed` 配置及未切换目标的对照。旧的 2×2 测试帧已更新为 PTY 实际允许的 4×2 最小尺寸；原同步 Context 断言改为先验证 Pending，再等待真实 PTY resize 完成并验证 Context。此前两次 fail-fast 定向运行分别以 100 退出，原因即上述旧断言；修复后的结果如下。

以下均为 Linux x86_64 的 `hako`，退出码均为 0：

- `./hako env CARGO_PROFILE_TEST_DEBUG=0 CARGO_BUILD_JOBS=1 cargo nextest run --locked terminal_host --no-fail-fast --status-level fail --final-status-level fail --failure-output final --success-output never`：38/38，包括真实 PTY 上下文确认、尺寸完成、公共焦点、慢消费者、输入顺序与所有权隔离。
- 同一 `hako env` 前缀执行 `just test-one client::shell::tests::dock`、`just test-one pty::actor::unix::tests`、`just test-one host_context_ack`、`just test-one frozen`：分别 14/14、28/28、2/2、10/10。
- 同一前缀执行 `just test-one input_batch_limits_utf8_bytes_repeats_and_scroll_expansion`、`just test-one terminal_surface_manifest`、`just test-one terminal_surface_changes_after_install_preview_abort_build`、`just test-one terminal_instance`：分别 1/1、2/2、1/1、2/2。
- 同一前缀执行 `just test-one generated_protocol_schema_artifact_is_current` 和 `just test-one advertised_client_shell_method_shapes_stay_at_the_v1_contract`：均 1/1；未设置 schema 更新开关。
- `./hako python3 -m unittest scripts.test_docs_translation_parity`：4/4。
- `./hako just lint`：`cargo fmt --check` 与 Linux `cargo clippy --all-targets --locked -- -D warnings` 均通过；`git diff --check` 通过。

完整 Linux 测试套件和最终独立检查由主会话安排；上述定向检查不是其替代。

### 最终固定几何性能复测

在同一 `rust:1.96.1-trixie` 镜像、Linux x86_64、2 CPU、4 GiB 内存 / swap、单编译作业、120×40 几何执行：

- `./hako cargo test --release --locked --bin herdr server::render_scale_benchmark::render_scale_profile -- --exact --ignored --nocapture --test-threads=1`：候选版 1/1，exit 0。
- `./hako cargo test --release --locked --bin herdr server::render_scale_benchmark::dock_render_scale_profile -- --exact --ignored --nocapture --test-threads=1`：可见宿主 1/1，exit 0。
- 因首次候选测量的隐藏路径较原始基线慢，另以 `git archive HEAD` 还原 `f4b0ad89` 的独立基线源码，使用独立 Cargo 缓存和 target、只读挂载工具链及 `.git`（保持 fixture 的分支信息），在相同镜像与资源限制中执行上面的核心 `cargo test` 命令：1/1，exit 0。sandbox 不允许创建 `.git/worktrees`，故使用源码归档；根 build 脚本不依赖 Git 构建身份。第一次将独立副本放在 `/tmp` 内存文件系统时编译被 SIGKILL（exit 101）；迁移到本次创建的独立磁盘目录后成功，两个临时目录均已清理，候选 target 未被覆盖。

紧邻执行的核心中位数如下，单位 μs，括号中为候选相对于独立基线的变化：

| 场景 | 基线 1 / 15 | 候选 1 / 15 | 变化 1 / 15 |
| --- | --- | --- | --- |
| 后台 Space | 655 / 669 | 634 / 657 | −3.2% / −1.8% |
| 活动 Pane | 672 / 748 | 681 / 743 | +1.3% / −0.7% |

较早候选运行曾测得后台 750 / 768、活动 807 / 817 μs；紧邻基线复测未重现该差异，单次墙钟样本不能确定波动原因。当前数据未显示隐藏路径的稳定增长。

同一候选版、右栏模拟持续输出时，后台 1 / 15 从隐藏 663 / 673 增至可见 902 / 905 μs；活动 1 / 15 从 670 / 738 增至 873 / 929 μs，即增加 191–239 μs、约 26–36%。按各阶段分别计算的中位数，服务端 Pane + 独立终端渲染及完整帧编码约增加 63–98 μs，客户端解码和合成约增加 125–140 μs；阶段中位数之和不必等于总时间中位数。实验不包含进程启动、PTY 字节解析或上下文文件 I/O，不能代替行为测试；无输出与隐藏早退由定向测试验证。原完整 `just bench-render-scale` 的原生图像 CoW 场景在修改前因容器文件系统不支持 reflink 失败，仍未取得该场景通过证据。

### 真实调试终端验收

使用独立 XDG 配置和状态目录、独立 tmux server 及命名调试会话，清除继承的 Herdr socket 覆盖，通过 `./hako … cargo run --locked` 链接演示插件并启动两个真实客户端。注册、启用及禁用均经 CLI 完成；通过客户端画面和命名会话的 JSON socket 验证：

- `prefix+u` 打开演示插件，显示 `w1:t1`、`w1:p1` 和 `/app`；`prefix+Tab` 将键盘输入在 Pane 与插件之间切换，新建 Tab 后更新为 `w1:t2`、`w1:p2`。
- 两个客户端分别显示不同 Tab 的上下文，`terminal.instance.list` 返回各自的实例；在第一个客户端按 `q` 退出插件后，第二个实例继续运行并接收输入。
- 另一次隔离会话中，将一个客户端切换到新 Space；两个客户端分别显示 `w2:t1` 和 `w1:t1`。使用 `prefix+q` 断开第二个客户端后，其实例从列表消失而第一个实例 ID 不变；重新连接后出现新的客户端和实例，原实例仍然不变。
- 禁用插件后实例列表为空，普通 Pane 仍能运行 `printf PANE_OK`；重新启用并显隐后插件可再次启动。隐藏时 API 报告 `visible: false`，恢复后显示新 revision。
- 将终端从 160×40 改为 100×30，插件报告 28×30；使用 SGR 鼠标拖动分隔线后报告 34×30。缩到 40×20 时右栏让位，恢复后重新显示。使用过期 `boot_id` 关闭实例返回 `stale_boot`。

完成后停止该命名会话，删除本次创建的 tmux server 与隔离目录。该人工验收使用本地 Linux 调试端点；远程和旧端点的兼容性由上述协议与降级测试覆盖。

### 完整 Linux 检查进展

- 首次 `./hako env CARGO_PROFILE_TEST_DEBUG=0 CARGO_BUILD_JOBS=1 just test` 在第 1595 项停止：新增 Kitty 遮挡测试的夹具把右栏第 0 行减去 Pane 第 1 行，发生无符号下溢。修正测试点后，失败用例 1/1 和 `client::shell::tests::graphics` 8/8 通过。
- 使用相同环境运行 `cargo nextest run --locked --no-fail-fast --status-level fail --final-status-level fail --failure-output final --success-output never`：4262 项中 4261 通过、1 项失败、18 项跳过。失败项是当前服务器可选能力列表的旧断言缺少 `terminal_host_v1`，并非 generation-1 冻结合同；修正后该项 1/1、`protocol::endpoint::tests` 10/10 和 `frozen` 10/10 通过，冻结 fixture 未修改。
- `./hako just maintenance-test ui-hot-path-architecture-test integration-assets-test docs-contract-test` 退出 0；其中维护 Python 测试 174/174、UI 热路径约束 6/6，另有 Bun 集成资源和文档合同测试通过。由于本 fork 不含 `.github/workflows/`，5 项上游发布 workflow 检查按仓库规则跳过。
- 图像夹具修正后 `./hako just lint` 再次通过；端点断言修正后 `cargo fmt --check` 及上述定向测试通过。
- 最终使用相同 `hako env` 前缀重新运行上述完整 nextest 命令：4262/4262 通过、18 项跳过，exit 0。Linux lint 与完整测试各组成部分均已通过；按项目默认只构建验证 Linux x86_64，未构建 Windows 或 macOS。
