# SSH 认证验证记录

## 2026-12-21 基线

- catrice 作业 ssh1221-auth 负责身份参数、只读状态、失败分类和测试。主会话负责 Linux 验收和连接方案评审。
- 本机 apne3-ops-bastion-04 与 lab-aio（hack4fun）均为 OpenSSH 10.0p2、Herdr 0.9.5。两端旧程序 SHA-256 均为 f8a14bced3076e20e07b3f13afa9c6bdd04cc0ac9df2731884b886cd2879e8c0，匹配历史记录 3618c3c4。默认服务运行中，协议 22、端点代次 1，文件、文本预览、Git、搜索可用，图片限彩色缩略图。未替换安装或启动交互会话。
- 旧客户端在 -i /nonexistent --remote lab-aio status 时报告不支持命令。正常 SSH BatchMode 与原生 status 均成功。两端 repo 有暂存、未暂存和未跟踪文件，plain 均在 Git 外。
- 代码走查发现交互路径先探测 Windows，再执行 uname，接着在登录 shell 查找程序，失败可重试 /bin/sh，最后枚举已知路径。原 remote_binary_on_path_any 在两次查找都未区分 255。各步骤可产生独立连接，无法从提示次数推断密码错误。Windows 现场最后一次 255 原因待实机验证。

## Linux 首轮与返工

- 自动审批拒绝 hako remote 的源码上传与远端测试。本机使用 HAKO_MEMORY=9g ./hako 运行 Linux x86_64 检查。未改默认资源限制。4 GiB 下有一次 rustc SIGKILL。
- ssh1221-auth 第 1 轮实现参数、SSH/SCP、桥接、重连、帮助与诊断。remote:: 146 项通过后，实机发现缺失 -i 文件仍可借助其他凭据成功，退回。扩展测试还发现认证期间的多行错误丢失上下文，修复后 ssh_check_message_is_visible_while_authentication_waits 单测通过。
- 第 2 轮补本地文件校验与复用隔离。新编译的 target/debug/herdr 使用真实 SSH 配置、默认会话和配置中的身份路径。两种 -i 顺序的 status --json 均返回 compatible=true、running=true，目标版本 v0.9.5-sparkuru-patch-v0.4.5-0045。未强制 IdentitiesOnly，不能据此断定服务端实际选择了哪个密钥。缺值、目录和不存在的含中文空格路径均在本地报错。未读取密钥内容进行分析。Clippy 通过。433 项中 432 项通过，交互桥接参数断言暴露 SSH/SCP 与桥接的未托管复用设置不一致，退回第 3 轮。
- 第 3 轮统一显式身份在无专用 socket 时的 SSH、SCP、桥接隔离。最终 HAKO_MEMORY=9g ./hako cargo nextest run --locked --no-fail-fast -E 'test(remote) | test(ssh_) | test(workgroup) | test(saved_) | test(status_)' 通过 433 项，跳过 4055 项，运行 ID fc2d792d-807c-4666-8137-18ed7a4bbf3d。cargo fmt --all -- --check、cargo clippy --all-targets --locked -- -D warnings 和 git diff --check 通过。
- 尚未实现跨平台单连接认证。Windows、macOS、隔离密码账号、首次信任与密钥变更、交互安装和断线重连仍需验证。原生 CLI 只读验证使用第 2 轮构建，第 3 轮变更影响未托管的交互命令，已用上述测试覆盖。

## 远端单连接实验

用户已明确授权本次会话同步工作区和远端构建。仅在 lab-aio（hack4fun，Linux x86_64）使用 hako remote，未在本机编译或执行测试。ssh1221-lab 两次被终止，已确认子进程退出且未生成文件，由主会话接手 scripts/server-lab/single_ssh.py。ssh1221-posix 负责 Rust 实现。

基线构建 herdr-build.f6mCjylV，SHA-256 73a94e3e2d4972a53f19492b6da23323c712709ca49e3e99d8b5a5b8b564aebb。run-dMu8JUZl 使用仅密码模式和禁用复用的临时 Linux 容器。未知和变更密钥的 status 均失败且未改写 known_hosts。交互首次指纹匹配，拒绝未保存，再次确认后已保存正确指纹。纯密码 status 未提示、返回认证错误。sshd 记录一次成功登录，此后出现第二次密码提示，基线停止。未使用日常服务或个人身份文件。

ssh1221-posix 首轮长时间未写入实现，确认中断并回收进程后，主会话接手 Rust 实现，原会话第 2 轮只写 single_ssh_tests.rs。额外覆盖畸形帧、截断及超时。实验仅显式启用，Windows 远端与默认模式保留。启用后遇到已有联邦端点所需额外非交互协商时，仍可能需要可复用连接或密钥。

- 已安装设备 run-AuxDIAXr，调试构建 6e59e943a71671b44d8b6b269dd5b2d1640d537db55ac61fcb856e5d23265de0。首次信任拒绝和确认、只读状态及仅密码直连通过。密码提示和 sshd 成功认证各 1 次，远端主机名回显验证成功。
- 空设备 run-FNGgAHKw 和 run-5Js2GxGr 在安装登记阶段失败。调试构建默认 .herdr-dev，现有安装逻辑使用 .herdr，未放宽路径校验。herdr-build.t2fiqqCr 使用 CARGO_PROFILE_DEV_DEBUG=0 cargo rustc --locked --bin herdr -- -C debug-assertions=no 构建，采用正式版目录规则，不属于正式发行包。SHA-256 1ee025ebf6e818b7dc00fce420240e24082af9a5f0beac31a20882f8a99c074f。run-ucmOd45Z 安装确认、二进制传输、安装登记和终端主机名回显通过，密码提示和成功认证各 1 次。没有修改已有安装。

远端最终检查通过。herdr-build.HKBmVUfm 的 nextest 运行 51d3f97d-4189-4481-914f-fe92aa22e63f，过滤条件为 test(remote) | test(ssh_) | test(workgroup) | test(saved_) | test(status_)，440 通过、4055 未选。herdr-build.OSHLOxN1 的 cargo clippy --all-targets --locked -- -D warnings 和 herdr-build.4nJ6U4ke 的 cargo fmt --all -- --check 通过。实验目录未残留设备私钥或客户端容器。未验证 Windows、macOS 原生客户端、MFA、实际网络断线重连或 Windows 远端。未更换本地预览或远端安装。

## 2026-12-21 原生客户端验收

用户明确授权 Windows x86_64 和 macOS arm64 验收构建。所有编译在 lab-aio（hack4fun）的 herdr-build.ifPoEBD8 隔离目录执行。hako remote 载入已有 SDK 的独立副本和当前工作树。src、crates、vendor、.cargo、Cargo.toml、Cargo.lock、build.rs 的文件摘要与本地输入一致。使用 dev profile，关闭调试信息与 debug assertions，未生成发布包。Linux 目标是 run-5HO0uUIb 的临时 full 设备，原生 SSH 仅监听回环。Linux Herdr 0.9.5，摘要为 1ee025ebf6e818b7dc00fce420240e24082af9a5f0beac31a20882f8a99c074f。独立的 SSH 端口转发只负责传输。未使用 SSH 包装器。测试应用数据与用户安装分离。

### macOS

- Apple Silicon 主机 mba（ec2-i-ap-northeast-03）。从停止的 herdr-verified 基线克隆 ssh1221-check，控制台公钥与固定记录一致，校验 herdr-mac01、tester、macOS 14.8.7、arm64、OpenSSH 9.9p2。客户端为独立路径 ~/check/herdr，0.9.5，Mach-O arm64，SHA-256 275bded2415f9a7cef8d64a31ad7b82b1846a7b6897d5251fe596197a74e3cb1，与构建端和 Mach-O 检查一致。
- 在真实终端启用 HERDR_REMOTE_POSIX_SINGLE_SSH=1，核对指纹后确认信任。纯密码提示 1 次，sshd 成功认证 1 次，远端终端执行 hostname 的结果匹配隔离设备。相对路径含中文和空格，-i 两种位置在仅密码目标的 status --json 都返回认证失败、退出 1，未改写 known_hosts。密码提示处 Ctrl+C 退出 255，端口拒绝连接退出 1，均没有新增成功认证或残留客户端。这是连接建立前失败，不是运行中断线。
- 反向验收使用实验目录中 macos_probe.py 的独立副本，仅调整二进制位置与期望 SHA。probe-y0sfyzre 首次与重连均为 0.9.5，boot 733-1797839398351693000，shell PID 和 TTY 持续，文件、文本预览、Git、字面搜索、图片能力可用，search 为 false。临时命名服务已停止。

### Windows

- 经 windows-iidaro 跳转到 dev@192.168.9.24 时握手超时。用户指定另一台 Windows 测试机 windev，已写入 development.md。实际身份 DESKTOP-T9FOF7M、desktop-t9fof7m\\wkyuu，Windows 10 AMD64 19045.6466、OpenSSH_for_Windows 9.5p1，已有 Herdr 0045。专用临时目录中的 ConPTY 三个文件均符合 packaging/windows/conpty.json。
- Windows 候选 0.9.5，SHA-256 88d58dfa74b200cbb4409ede1ffb1b19218edf43e906359b7b43feedb692738c。首次核验指纹并确认。已信任后通过 PowerShell 显式设置 HERDR_REMOTE_POSIX_SINGLE_SSH=1 复测，密码提示两次，服务端接受一次。桥接报 Windows 管道错误 231，未取得终端执行证据。第二次提示时停止输入。根因待查。
- Windows 仅密码目标和仅公钥目标各试两种 -i 位置，status --json 均超时退出 1。仅公钥时原生 ssh -i 返回正确主机名，sshd 记录同一 Windows 测试公钥成功三次，含两次 Herdr 请求。lab-aio 别名 status 也超时，服务状态与能力未知。macOS 仅公钥目标两种 -i 位置均退出 0，Linux x86_64 0.9.5 compatible=true，文件及纯文本预览可用，图片能力有限。
- 已核对原始前缀和完整文件摘要，仅移除本次 [127.0.0.1]:49781 新增记录。windev 的 known_hosts 恢复至 3531 字节，SHA-256 52E99DFA75D2B69A37DBA71A1C77008D917BABD3B96470454948E99A26F858D4。临时 Windows 目录及密钥已删除，未替换安装。已销毁 full 设备、关闭隧道并删除 ssh1221-check，herdr-verified 保持停止。

## 2026-12-21 Windows 桥接和重定向回归

- lab-aio（hack4fun）通过 hako remote 编译，windev（DESKTOP-T9FOF7M）使用独立临时目录。目标 herdr-full-324213fab97caf1b，Linux x86_64 0.9.5，设备 9dfa85b49315。最终版本 herdr-build.xIEmfBgd 的 Windows x86_64 0.9.5 在两端 SHA-256 均为 09defc2b3732130469210469553dc2bab6a9479c385e22ebb0da8a586409d39d。未替换安装。
- 监听器接受时设置流非阻塞，SSH 写管道仅在模式设置遇到 231 时有限重试。未单独归因两个改动。首版首次信任核对指纹，最终版已信任。两次均开启 HERDR_REMOTE_POSIX_SINGLE_SSH=1，均出现一次密码提示、一次成功密码认证，终端执行 hostname 的结果与目标一致。测试控制端发送 Ctrl+D 后仍有子进程，按路径核对后终止临时客户端，未验证自然退出。
- 无终端的 PowerShell 子进程实验中，七种标准流重定向组合里，四种捕获 stdout 的组合都在读到 hostname 后超时，其他三种成功。OpenSSH 9.5p1 日志停在 chan_shutdown_write。单改输入或输出仍会超时。最终版对 Windows 双重定向的非交互 POSIX 探测使用 ssh -n 和已有 Base64 命令，stdout、stderr 分开捕获。精简目标缺少 base64 的情况未验证。
- 仅公钥时，真实控制台和重定向环境分别验证相对路径带空格的 -i 两种顺序。四次 status --json 退出 0，0.9.5 compatible=true、running=true。sshd 记录对应测试公钥。仅密码时，重定向环境两种顺序均退出 1，诊断含 authentication failure、SSH exit 255 和 Permission denied (password)，未超时或新增信任。真实别名 lab-aio 的默认服务 0045 运行中，协议 22、端点代次 1 兼容，文件、文本预览、Git 和搜索可用，图片限彩色缩略图。未验证 MFA、断线重连或 Windows 目标。
- 远端中间版 nextest eb97a551-5571-47d3-bcde-86b085686e6a 共 441 项通过。双流捕获定稿后 herdr-build.DkIODvcn 的 nextest e9df734e-4612-43ee-968b-962befbf18ac 运行 remote::process 和 remote::attach::tests::bridge_ 共 14 项通过。cargo fmt --all -- --check 与 cargo clippy --all-targets --locked -- -D warnings 通过。
- 检查未发现遗留捕获文件。核对完整哈希和原始前缀后仅去除本次回环记录，known_hosts SHA-256 恢复 52E99DFA75D2B69A37DBA71A1C77008D917BABD3B96470454948E99A26F858D4。已删除临时 Windows 测试目录和私钥、销毁 Linux 设备并关闭隧道。

## 2026-12-21 双因素、断线和 Windows 目标

- 本轮 Linux amd64 客户端来自 hack4fun 的 herdr-build.mGBer9e7，hako remote dev profile，关闭 debug assertions 和调试信息。Herdr 0.9.5，SHA-256 0425bfe0189fb95c3bf045b8f4a2461ba55fa56d1b855d3f9969fcc988839136。实验工作区 sshwin-sRqKlBGy。未在本机编译或替换安装。
- Linux full 通过 single_ssh.py --mfa-reconnect。OpenSSH 强制 publickey,password，私钥在一次性客户端生成。默认日志只提供最终密码成功记录，改用隔离监听器的 VERBOSE 后取得两次完整认证，每次同一来源端口先通过公钥再接受密码。两次密码输入，未完成的第一因素为 0。终止客户端唯一 SSH 进程后观察到 lost connection to remote Herdr。手动重连后 shell PID 仍为 256，并从该 shell 读回原随机变量。未验证自动恢复或 OTP。仅密码 full 和 empty 也通过，每次提示一次、成功认证一次，empty 明确确认安装。
- 独立 Linux full-cc4180cb3c8b 通过加密 Ed25519 密钥验证。相对文件名为「测试 key」。无 agent 时批处理查询拒绝认证，交互输入密钥口令一次后远端终端执行 hostname 回显正确。启用一次性 ssh-agent 后，使用配置别名、不指定密钥及 -i 两种位置的 status --json 均返回 0.9.5、运行中、兼容。密钥和 agent 随容器销毁。
- Windows 目标来自独立差分盘，KVM herdr-win01，tester，10.0.26300.0，固定主机密钥。0040 可执行文件 SHA-256 19bb4402206c2b639546115956e6bc2c05f857c2b9cabaff86ba771693fb675b。probe-bn0o0qzr 只读探测及 -i 两种位置均报告兼容、not_running，能力未知。通过另一个 SSH 会话前台运行 herdr server，拒绝重启。此项不证明冷启动或脱离 SSH 后的存活。
- probe-posllijl 暴露了旧配置目录和下载提示变更。修正 windows_probe.py 后，probe-1n8195bu 从新客户端完成全程操作，实验副本只调整 Linux 候选路径。Windows 目标保留默认连接路径。原生 PowerShell 输入、101 至 131 列 ConPTY 调整、中文空格文件与文本预览、断开后重新连接成功。服务 PID 和安装摘要未变。文件、预览、Git、搜索、字面搜索可用。原生下载报 Outside workspace，无本地文件。0040 原生上传不可用。SFTP 双向校验摘要 2ef5c3e49c2a64e7759316ab42cb633fd21f79d59af1547c11483a228a8ecc04。
- 停服后复查 not_running。通过本次虚拟机监视器关机，qemu-img check 无错误。临时磁盘、固件变量和 TPM 副本已删除，转发停止。无本次测试容器或设备私钥残留。Windows 目标仅做公钥验收。单 SSH 模式依赖 POSIX 引导，未知目标仍需保留 Windows 探测。

## 2026-12-21 默认单连接与版本准备

- 已将直接交互连接切换到默认单 SSH。统一启动命令在 /bin/sh、cmd 和 PowerShell 5.1 分别验证了分支选择。Windows PowerShell 的控制台流在第二次读取时可能卡住，复现后用同一 SafeFileHandle 的 FileStream 连续完成八次交换。脚本依赖 Windows PowerShell 5.1 的内部句柄字段，受限环境可能不支持。通过 HERDR_REMOTE_POSIX_SINGLE_SSH=0 可退回旧流程。没有自动重试认证或安装。
- 未提交工作树在 lab-aio（hack4fun）经 hako remote 构建。herdr-build.74KsIjGJ，dev profile，关闭调试信息与 debug assertions。三个候选均显示 0.9.5。SHA-256 分别为 Linux x86_64 5383ee0810b02e7b7797d9d6bc1be42a50dd4b379c6c383e30be0a79abca2d8a、macOS arm64 51ff21fad06cb4665f0950e3023e0b4367eadfde17e271bbcee7e1155d7f3e31、Windows x86_64 cb1274f8db424ad5c971af8f36c22768058bca56d657dbe177caad4205addda8。验收设备摘要与构建端一致。未生成发布包，未替换安装。
- Linux 早期默认构建 eadd7046 在隔离 full、empty 中均为一次密码提示和一次成功认证，empty 确认安装。定稿构建再次验证公钥加密码的传输中断与手动重连，各次均完整认证，断线提示 lost connection to remote Herdr，shell PID 257 和随机变量保留。Mac herdr-mac01 和 Windows DESKTOP-T9FOF7M 在无环境开关时连接同一隔离 Linux 设备 herdr-full-005309fda2a51a3c。两端首次核对指纹，密码提示和 sshd 成功各一次，原生终端执行 hostname 均匹配目标。测试控制器结束后按路径核对并关闭了 Windows 临时客户端。
- Windows 目标 herdr-win01 使用隔离差分盘、固定主机密钥、tester 公钥和独立的 0040 前台服务。probe-2bnhos99 验证默认连接、PowerShell、ConPTY 101 至 131 列、中文文件预览、重连及进程和安装摘要。旧版原生下载仍报 Outside workspace，原生上传不可用。SFTP 仅作对照。另以 cmd 和 PowerShell 分别运行驱动程序，向两种允许的安装临时路径发送各 1048580 字节含 NUL 和非文本内容的样本，远端哈希均匹配，未执行样本。未验证实际 Windows 首装、Windows 目标纯密码、MSYS、受限 PowerShell，或已保存机器需要额外端点协商的密码场景。
- 清理完成。windev 的 known_hosts 恢复 52E99DFA75D2B69A37DBA71A1C77008D917BABD3B96470454948E99A26F858D4。Mac 克隆已关机并删除。Windows 0040 停服后为 not_running，ACPI 关机未生效，核对 PID、名称和独立磁盘后通过 QEMU monitor 退出，qemu-img check 通过。差分盘、复制的 TPM 和变量、临时测试目录、转发及容器已回收，保留远端构建目录与验收记录。
- 首轮集成测试中 handoff 的 SSH 替身不支持新协议。更新替身与认证输出测试后，在 herdr-build.fs6aYgS7 运行 nextest 4ea7b333-7d9e-4231-b45a-1e2f1253836f，455 项通过，4043 项过滤。包含 machine_setup 与 remote_attach 两个集成测试二进制。
- 远端 cargo fmt --all -- --check 和 cargo clippy --all-targets --locked -- -D warnings 均通过。工作区 git diff --check、任务上下文校验通过。
- 在 lab-aio 的 herdr-win01 独立差分盘直接将原路径的 0040 替换为 herdr-build.RKSx0FBs 构建的 Windows 0046。启动后 SHA-256 为 cfb4a3bb659b700c68623ca1e7428beff3f995d8e6bebb4e021365523ec2709f，与产物一致。保留 /opt/herdr-workspace/lab/ssh0046-jcktwI3m，已停服关机，qemu-img check 通过。
- probe-00oo75je 使用 Linux 0046、公钥和 Windows 0046 前台服务。PowerShell、ConPTY 101 至 131 列、中文空格文件预览和同进程重连通过。实验室脚本副本改用已有目录 /tmp 并展开详情，原生下载仍报 Remote · Outside workspace，上传不可用。SFTP 往返摘要一致，已清理上传副本。该机禁用密码认证，直接替换未覆盖首次安装。
