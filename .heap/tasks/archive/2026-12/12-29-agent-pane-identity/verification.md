# Agent 窗格归属与重启恢复验证

2026-12-29，master 基线 503a94e8，Linux x86_64，lab-aio（hack4fun）独立 hako 快照。所有可执行验证在远端临时容器中完成，未操作日常服务、实际工作终端、历史会话或安装。

## 首次错位

- 原生 Codex CLI 0.180.0，无凭据的临时 HOME，默认 .codex，workspace-write，回环 Responses 模拟端。三个真实 TUI 分别连接独立 PTY，其中 A 和 B 同目录，C 不同目录。A 启动的 managed daemon 在整个实验中保持同一 PID。仅为这次合成实验信任记录 SessionStart 的测试 Hook。
- 三个前台各自的 OSC 7577 都能核对本终端令牌、前台 PID 及不同的 UUID，其他两枚令牌无法通过校验。三个 SessionStart 的 ID 各自与前台 UUID 一致，祖先都有该 daemon，但三次 HERDR_PANE_ID 都是 A。可见错位在 Hook 发出请求之前已经发生。正常退出时三个前台都发送了 clear。
- 在同一个模拟 managed daemon 祖先下，旧 Hook 的负向回归按预期失败，错误发送了请求。替换为 v11 后 cases::hooks 共 21 条通过，含普通 CLI、带终端的私有 app-server、无控制终端的后台和独立进程组。实际 CLI 的观测 Hook 与 Herdr Hook 回归分开验证。
- 版本对应源码和适用条件见 design.md。OSC 令牌仅用来核对该 PTY 的报告，不能防御已掌握同一用户权限且能读取该令牌的恶意本地进程。时间戳精度为秒，同秒切换按终端字节流顺序处理。

## 运行时与恢复

- 独立命名 Herdr 服务，正常 CLI 创建三个真实 Shell 与 PTY，两个同目录、一个不同目录。模拟 Codex 用可执行文件及真实进程组，发出带令牌的协议报告并调用临时安装的 Hook。A 切换会话，B/C 不变。错令牌、迟到 Hook、两次继承其他窗格环境的报告均未覆盖或清空记录。
- 冷启动只停止并重新运行上述隔离服务，逐项核对持久化引用和新进程实际 argv、终端 ID、窗格及 cwd。三个进程都只运行 codex resume 加对应 UUID。没有重启真实电脑，也没有用真实模型恢复历史对话。
- OpenCode 完整 TUI 的 V2 双客户端测试共用一组服务端事件，两端独立选根，切换后旧子会话事件不串入新根。V1 run/Mini、共享 server 的职责与 V1/V2 TUI 既有保护见 research/other.md。此轮未证实完整 TUI 发生同类错绑，产品插件不变。Claude Code 补齐主会话 fork 允许替换，子 Agent 的 SessionStart 不上报。两者均为集成资产和状态机测试，未在真实账号下执行交互。
- 原始静态研究是候选风险清单，以本文件及最终源码为准。对旧快照不伪造已验证来源，也不迁移历史错绑。旧 Hook 不能获得新版祖先过滤，旧 Shell 在线交接不会获得新环境变量。非 Linux、SSH 内层客户端、复用器和其他不发送 OSC 的场景不能保证共享后台自动续接。

## 协作

Catrice identity1229，OpenCode 默认强度。codex / other / server 做独立研究，verify 核验 Linux 前台，pty 接收报告，state 处理持久化与 Claude fork，hook 过滤祖先，opentest 覆盖双客户端，smoke / cold 准备隔离脚本。MA 复核代码、校正隔离样例、执行远端验证。可复核的本地临时脚本和脱敏合成实验日志位于忽略目录 .local/identity1229/，分别为 default-home.py、short.py、real.log、red.log、green.log 和 cold7.log。

## 最终检查

- 源码和检查产物以 lab-aio 原 hako 快照为准。最终生产代码通过 cargo fmt --check、Clippy 全目标 -D warnings。最终冷启动复测见 finalcold.log，Linux debug 构建 SHA-256 为 19618aa506bad63aa81f05ff95766d81d7e26defa005f7e9ff71b0038b10f70f。最终仅修正了一个测试中合法单令牌的预期值。
- Rust 共 4915 项分批通过、21 项跳过。默认串行 serial.log 覆盖 491 个主程序单元测试以外的用例，运行到第 3453 个用例时在单令牌断言处停止。unit.log 完整运行主程序单元测试，4423 通过，只有该断言失败。修正后 last.log 的格式和 Clippy 通过，首次 nextest 过滤表达式语法错误，改用 test(token_environ_stat_and_identity_checks_are_strict) 后 last2.log 复测通过。没有把三次运行相互重叠的测试重复计数，也没有宣称单次连续全绿。
- 在非默认 HAKO_TEST_THREADS=2 时，70 窗格 live_handoff_carries_more_panes_than_one_scm_rights_message 曾报告 handoff stream closed while reading line。默认单线程在时效样例调整前后均通过。未改动交接代码和验收条件，并发下的原因未定。
- just maintenance-test 通过 174 项，按 fork 约定跳过 5 项上游发布工作流检查。UI 热路径架构检查通过 6 项，集成资产 56 项，文档契约 7 项。Trellis implement/check 均为 6 项，architecture.md 超出自动注入长度，已显式要求完整读取。未跑非 Linux 目标。没有执行提交、推送、安装更新或线上交接。
