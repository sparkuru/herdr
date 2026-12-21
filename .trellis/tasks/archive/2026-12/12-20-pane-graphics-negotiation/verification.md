# 面板图片验证记录

2026-12-20，基线 3618c3c4，远程开发机（Linux x86_64），隔离目录 graphics1220.rCToL9OJ。使用 ./hako cargo build --locked，Herdr 0.9.5。catrice 作业 graphics1220-pane 负责面板协商实现及测试代码，主会话负责独立验证。

无 TUI 客户端时，在独立命名服务的新 PTY 中切换 raw 模式，按 implement.md 发送查询 31 和主设备属性请求，读取后恢复模式。服务端打开时返回 `\x1b_Gi=31;OK\x1b\\\x1b[?62;22c`，关闭时返回 `\x1b[?62;22c`。原始结果为 gx1220base2.out 和 gx1220off1.out。第一次尝试把 JSON 按列解析，未取到面板 ID，已改为从 workspace create 的结果读取。临时测试服务已关闭。

普通交互启动在配置加载前调用 maybe_run_startup。显式 server 分支提前进入 run_server。配置重载已有要求重启的提示。上述 PTY 实验只证明无客户端时的误报，不能推断历史迁移因果。

OpenCode 作业 graphics1220-pane 反复读取上下文后由主会话暂停，退出码 130，未写入应用代码。迁移顺序的补充试验在第一组进入查询前退出，尚无结论。

## 续接与同版对照

主会话恢复已有任务，两个上下文各六项校验通过。catrice 原作业 graphics1220-pane 第二轮沿用 DeepSeek，因 429 退出，无代码写入。使用用户当前的 opencode-go/subq-savant-1.4-free 分工，graphics1220-handshake 负责端点、客户端与活跃连接交集，graphics1220-query 负责 libghostty-vt 查询回调、Rust 绑定与测试。主会话负责新建和恢复面板接入、迁移提示、文档、集成检查和独立验收。保留原有 hako、scripts/test-hako.sh、scripts/hako-remote.sh 和 development.md。

原始 3618c3c4 构建在 hack4fun 和本地 apne3-ops-bastion-04 的 SHA-256 均为 f8a14bced3076e20e07b3f13afa9c6bdd04cc0ac9df2731884b886cd2879e8c0。隔离 HERDR_HOME 和 XDG 路径，命名服务使用独立 socket。远端 /tmp/gx.XaoPaEUC 在迁移 false 后启动仅返回 DA1。/tmp/gx.I8XZKE5x 在显式 server 启动后迁移相同设置，迁移前、迁移后、重载后均回复查询 31 OK 和 DA1，server reload-config 报 partial 并提示重启。确认配置生效时序，不推断历史版本回归。

本地 Xvfb + Kitty，原版 /tmp/gxlive.Z9BiGgLo 的无客户端、单开、混合、恢复单开、全部断开、单关和新面板均回复 OK。扩大屏幕后 /tmp/gxlive.6un6EwoC/off-after.png 记录 Codex 0.179.0 在单关连接后启动、粘贴 /tmp/herdr-img-check/sample.png 出现附件上方空白。该轮后续向已运行 Codex 的面板发 shell 探针未得到结果，改为在启动应用前测试。未发送图片。

lab-aio 的 ./hako remote just docs-contract-test 通过 7 项。首次 ghostty-vt 构建通过。查询测试早期快照漏写上传确认中的 p=3，实际字节为 i=7,p=3;OK，保留原行为并修正测试。

## 最终 Linux 验收

- 远端 hack4fun 的首轮 just ci 通过 4462 项，跳过 18 项。复核后把客户端初连和重连判断集中到 do_handshake，复用终端判断并在服务端核对非零尺寸，删去冗余测试。首次同步最终源码时，快照 vx7Gufiw 复用的测试二进制仍枚举已删除的 endpoint_hello_reports_pane_graphics_capability。源码 mtime 早于前一轮编译时间，确认后中断该次 nextest，退出 100 不作为验收数据。仅在新的远端快照中 touch 两个改动模块与绑定，强制 Cargo 感知变化。
- 最终快照 /home/lsf/herdr-build.6rvv8E5o，使用 HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote bash -c 'touch src/client/handshake.rs src/server/headless.rs crates/ghostty-vt/src/bindings.rs && just ci'。核对本地与远端任务相关源码、补丁、测试、文档哈希一致。Herdr 0.9.5，远端 target/debug/herdr 和本地 .local/graphics1220/herdr-verified 的 SHA-256 同为 d5c47050f5f740adeba5d0f6c7e9444ac37474a58f7b8514f3f727b4c5e699e6。未替换已有安装。
- 真实 PTY 查询 31 跟随 DA1，每次均有 DA1。服务端开启时 /tmp/gxlive.BbDLgNUf 的单开、关闭图形的客户端断开、热交接后重新连接和新建面板返回 OK。无客户端、混合、全部断开、热交接后未连接、单关均无 OK。服务端关闭时 /tmp/gxlive.dnm4sCdJ 上述九组均无 OK。两次 server.live_handoff 均成功并复用原面板。旧客户端接新服务 /tmp/gxlive.aftdOnkI 可以连接且无 OK。隔离服务均已停止。
- 本地 .local/graphics1220/evidence/ 保留 baseline.png、off-after.png、on-after.png、late-after.png。真实 Kitty 和 Codex 0.179.0，同一 PNG 路径粘贴。先连接再启动时，单关仅出现附件标记，原有四行留白消失，双开显示正确的红底青圆缩略图。先启动应用再连接时 /tmp/gxlive.Grw2jGv1 仅显示附件标记，无空白。缓存结果的进程可能需要重启。未向模型发送附件。
- 独立配置迁移实际接受、拒绝、目标 config.toml 冲突的退出码分别为 0、0、1，只有复制配置时出现重启提示，源文件与冲突目标均保留。没有自动重启运行中的服务。
- 尚缺 Windows 原生客户端经 SSH 的图片粘贴和实际发送复验。未运行 Windows 交叉目标，未操作现有默认服务。未知平台保守降级。共享 PTY 按整个会话活跃 shell 写端取交集，连接不同标签的客户端也会影响新查询。

最终 just ci 退出 0。格式检查、Clippy、nextest 4461 项通过（18 项跳过）、维护检查、UI 热路径与集成资产检查均通过。独立文档契约 7 项通过。git diff --check 通过。为避免注入截断，将协商规范独立为 pane-graphics.md，两个上下文各七项校验通过。任务未提交，R2 的 Windows 实机部分待验。

## 2026-12-21 用户验收与归档

Windows x86_64 首次构建复用了旧构建脚本，版本检查发现只有 0.9.5，在安装前停止。改用独立 CARGO_TARGET_DIR 和 HERDR_FORK_VERSION=0.4.5 重新构建。使用仓库脚本校验并打包 ConPTY，在 windev 的用户目录安装。新终端确认命令位置和 v0.9.5-sparkuru-patch-v0.4.5-0045 版本。程序 SHA-256 为 b31a7c6d38302c8863d94a3ac37b0917e9a72118208d6e7be09bf2e9f5e30d41。

用户提供 Windows 端 Codex 0.179.0 截图，附件标记上方未出现多余缩略图占位，并明确确认图片问题已修复，同意归档。截图能确认输入区显示，无法据此确认 SSH 连接路径或图片发送、识别结果。R2 按用户验收结论关闭，未单独验证的部分保留在此记录。SSH 密码重复提示和 -i 参数支持不在本次变更范围内。
