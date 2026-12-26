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

## 1226 联合更新
herdr-workspace-integration-1226-ssh 调查与 MA 复核。3d4154dd 至 fe38fc43 的 src/remote 未变。Windows 管道 231 和重定向的早期失败已有后续成功记录。脚本 single_ssh.py 调 devices.py 缺 profile，且缺 README 所列 baseline、empty 和 MFA 入口。已保存机器独立协商的纯密码风险仍需实测。xLtSEY3N 与 Windows 粘贴合并过滤 147/147，非设备验收。
旧预览 6663af3f 实验基线。hack4fun 的 /opt/herdr-workspace/lab/run-hRlMRX7n 认证负例后 docker top 失败，补 PID 列和脱敏行号。run-f4AC4V6N 下 --auth-checks 通过，首次拒绝、变更、取消、错误密码、非交互 status 和一次密码到真实终端。--mfa-reconnect 两次完整因子，Shell PID 260 保留。--key-agent 在 pre_attach_inventory 对 Accepted 的宽泛匹配失败，待区分公钥预检。设备均回收。
修复后的 --key-agent 在 run-f4AC4V6N 通过，pre_attach_logins 0，密钥口令一次，agent 三次 status 成功。ldH37pNU 中间构建 run-ipbok7Mg --profile empty 已确认一次安装、一次密码、一次 sshd 成功、终端 hostname、安装摘要与构建一致，设备回收。
Y1qIW7dr 联合候选 hack4fun /opt/herdr-workspace/lab/run-ffG4cfsv，--auth-checks、--profile=empty、--mfa-reconnect、--key-agent 四项通过，独立设备均回收。首次驱动把 --profile empty 作为单参数传入，解析失败后改为等号。密码与空设备各登录一次，MFA 两次完整认证，口令一次，agent 与中文空格相对路径由一次性客户端生成。以上仅 Linux 客户端至 Linux 目标。

候选 1 的 --saved-check 证实已保存同名目标和会话、运行中服务通过门槛后，额外 batch bridge 引发第二条连接，密码成功一次但终端未进入，saved_bridge_failed。--timeout-check 在第 115 秒仍等待，未从画面匹配超时信息，约 151 秒时实验退出，设备回收。ssh 第 6 轮增加只读 live probe。第 7 轮按 MA 兼容性评审加入可选 remote_endpoint_probe_v1 广告，未声明的旧助手仍使用原有 batch bridge，新助手失败不重试。把超时证据扩展至终端流布尔标记、退出状态与进程数，不保留正文。

a1GsJTyF 候选 2，hack4fun /opt/herdr-workspace/lab/run-qJBL2tA4。六组验证均成功，设备逐个回收。--saved-check 一次 SSH、一次密码、一次认证、一个 inactive probe、一个正常客户端，运行目标 Shell，停服探测拒绝且保持停服。--timeout-check 第 115 秒仍等待，120.24 秒退出码 1，终端原始流超时标记为真，tmux 重绘后的屏幕标记为假。零登录，零残余客户端或远端 Herdr，信任未变。--auth-checks、--profile=empty、--mfa-reconnect、--key-agent 也通过，独立的 MFA 重连两次登录。其他平台另见联合报告。

Windows 目标。windev-iidaro 与个人 windows-iidaro 确认过身份后均出现 No route to host。使用已授权的 hack4fun Windows KVM 基盘一次性差分盘、OVMF 和独立 TPM 副本，UUID 已与实验基线核对。固定回环和实验室已验证密钥，普通 tester，herdr-win01 AMD64，安装 0040，摘要 19bb4402206c2b639546115956e6bc2c05f857c2b9cabaff86ba771693fb675b。起初 not_running，能力未知。本轮启动 0040 专属前台进程 6080。probe-ise7d2vs 使用 a1GsJTyF，PowerShell 命令、101 到 131 列、中文空格文件预览、重连及 PID 与摘要通过。下载失败 Outside workspace，上传不可用。独立 SFTP 控制往返 2ef5c3e49c2a64e7759316ab42cb633fd21f79d59af1547c11483a228a8ecc04。详见 .local/preview/integration-1226/windows0040.json。未用旧端限制推断当前 Windows 服务行为。Linux 候选 2 查 mba status 返回 macOS arm64、0050 兼容、运行中，搜索仅字面。

## Windows 客户端至 Linux

固定来宾 herdr-win01 的首选 OpenSSH_for_Windows_10.4p1 为 HerdrLab 原生程序。一次性 Linux full 使用回环隧道。初次来宾缺 .ssh 目录，创建于本次差分盘。首次脚本仅允许系统 SSH，修为核对已知的真实首选程序。初版控制器 stdin EOF、长警告和重定向问题分开处理。重新分配 PTY 并持续保持输入，独立记录外层 SSH 传输退出码和 Windows 子进程 LABEXIT。候选 2 的 windows-status-hjwvw6hc.json 正向均通过。原生和 Herdr 的 console changed 返回 255 和 1，外层 PTY 却返回 0，初版判不一致，修订后必须核对进程标记、警告内容和外层传输结果。

实验分支 LX3LADXd 因 Zig 获取 translate-c 遇 TLS 初始化失败，复用上次相同 build.zig.zon 的全局缓存。9s41rZhT 试验 Windows 隐藏私有控制台，测试 144 过，但 windows-status-ntpv_99j.json 仍 8/9。未将无效修复纳入候选，ssh 第 9 轮完整撤回第 8 轮，实际源码与 source2 清单逐项一致。Windows 试验二进制 2b61370b 不交付。

独立 diagnose.ps1 在同一 Linux 变更主机密钥的监听器上直接调用真实 Windows ssh.exe，BatchMode、StrictHostKeyChecking、无 agent、无交互，异步同时排空两条管道。1 秒和终止前 stderr 均 61 字节，仅出现警告分隔线，stdout 为 0，changed、offending、strict、verificationFailed、denied 均 false。15 秒结束本次专属子进程，未获得原生退出码。此时不能凭分隔线推断密钥变化，保留超时，未尝试放宽策略或自动重试。控制台查询可以获取具体报错。

最终同时使用两端候选 2 的 windows-status-ujrgh494.json 为 8/9。两种 -i 顺序在真实控制台和 stdin/stdout 重定向下，均使用相对中文空格路径与隔离别名，查询到 0.9.5 兼容、未运行、能力未知，服务未启动。未知密钥拒绝，控制台主机密钥变化原生退出 255、Herdr 退出 1，重定向变更仍超时。配置和信任材料已核验回收，测试设备和隧道已关闭。Mac 客户端通过既有 lab-aio 别名和已配置身份路径的两种顺序查到 Linux 0050，记录在 mac2/key-{first,last}.json，未传输私钥。

## 2026-12-27 重定向复验

证据根目录为 .local/preview/integration-1226/。KVM herdr-win01 一次性差分盘，同一 sshd、合成错误公钥、严格验证、禁止认证和 agent。probeK1.log 中系统 9.5.6.2 和实验 10.4.0.0 双管道都只出现首行 61 字节，6 秒超时。使用 OpenSSH -E 写独立日志，两者均报 changed、offending、strict、verificationFailed，分别 210/304 ms 退出 255。这是原生 SSH 对照，不是两版 Herdr 的证据。

初版快照 bvf96ivd 未过 fmt。修正后 yq4J79s6 的 Windows lint 及 Linux remote:: 161 项通过。Windows 6 项聚焦测试通过，但 short1227.json 为 0/3，连接数均为 0。Herdr 报 Couldn't open logfile。禁止使用 windows4 作为交付候选。probeK2.log 中 10.4 的 20 组测试表明，在保留或放开父目录句柄、正反斜线四种组合下，持有 read 或 read/write 句柄都失败，新文件、关闭预创建文件、只持有 metadata 句柄都能写入。改为私有目录内独占新建，固定目录，仅用元数据句柄轮询，退出后 ReOpenFile 原件读取和清理。stdout 独立，stderr 与诊断共享 16 MiB，不重试、不改变信任策略。异常强制终止整个客户端时可能遗留私有日志，正常退出和受控错误路径由析构器清理。

最终 Windows 生产源码 mj0gl6yO，source5 摘要 979165e4f44e7d407b2655c291dd2f272d53d7e9fe0af1620196dba07fbfd468，Windows 0.9.5 主程序 5c819db8b392983d4a7943883c1587b6e0ea6f99db20a6ddde92568b97c95b7f。相对 source2 改动仅 src/platform/windows.rs、src/remote/attach.rs 和 src/remote/process.rs。fmt、just windows-lint、Linux remote::process:: 5/5，见 win5.log。两次 Windows 产物构建从分别 142+138 秒变为一次 234 秒，使用已有交叉环境内的 python3 scripts/windows_cross.py build -- cargo test --locked --target x86_64-pc-windows-msvc --no-run --bin herdr --test cli -j 1。此处 cli 为构建目标，未将其计入运行数量。

herdr-win01 默认 OpenSSH 10.4p1，hack4fun 一次性 Linux 0.9.5 目标沿用候选 2。run-JuHLaWih 完整矩阵 full1227.json 9/9，含原生对照、两种参数顺序、相对中文空格路径、重定向与控制台。变更密钥重定向 149 ms，单次转发，SSH 255，客户端 1，明确 host key failure、changed、verification failed。控制台 109 ms。run-wENiBu3u 快速矩阵 quick1227.json 3/3，变更密钥 143 ms。两轮合法密钥报告兼容、服务未运行、能力未知。每例信任不变、无捕获文件和日志目录残留，两轮回收记录均通过。包含 SSH 控制和设备准备的单次计时分别 114.92 与 46.796 秒，约减少 59%。计时不含构建和脚本上传。9.5 只做了原生 SSH 对照。

Windows 原生测试。首次运行时，系统以共享冲突 32 阻止对原日志换名。4etfKOXO 相对 mj0gl6yO 只改 windows.rs 的该测试，要求被阻止时读取原文且销毁目录，允许换名时保留读原件且不删除替换文件的断言。该机走拒绝换名分支。source6 摘要 dc1240a339a3d1469c7612748fb89a184fce0a74b3453328833424d5432e06f2，测试程序 6081534d8ae795f741aa118734830ca15dc50e0296b86ea8a69629abccc98ba7。两项日志测试及桥接取消先通过，随后同进程 bridge_drains_final_output_while_descendant_retains_pipes 等待超过 25 秒。独立进程执行该项及非交互、子进程捕获合计 8/8，11 个不同用例分组均通过。旧 windows2 的 5381499f 测试程序单项 0.13 秒通过，紧接桥接取消运行也超过 15 秒。保留既有组合超时限制，未改桥接实现、未跳过取消或排空断言。后续在 Windows 按独立进程运行这两个用例，分别设置超时。
