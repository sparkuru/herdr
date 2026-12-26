# Linux amd64 Server 实验室

在 lab-aio 的独立源码目录执行。需要 Docker、Python 3、OpenSSH 和已经完成 setup 的 hako。被测设备是 Linux x86_64 容器，不能证明虚拟机或其他平台的行为。客户端使用独立容器和宿主网络访问回环端口。设备与客户端均不挂载宿主目录，客户端只接收本次生成的设备密钥。不要把个人 SSH 文件放进实验目录。

```sh
umask 077
mkdir -p /opt/herdr-workspace/lab
RUN=$(mktemp -d /opt/herdr-workspace/lab/run-XXXXXXXX)
docker build -t herdr-lab:linux - < scripts/server-lab/Dockerfile
./hako cargo build --release --locked
cp target/release/herdr "$RUN/herdr"
```

旧版取自本仓库引入远端 Files 前的 `e4d85317ae305b160e4962fa08b3a19f717fbf86`。在该提交的独立源码目录同样执行 hako 构建，将产物复制到 `$RUN/old-herdr`。两版可能显示相同版本号，保留各自的提交、工作区差异和 SHA-256。仅跑 full 时不需要旧版。

```sh
python3 scripts/server-lab/baseline.py "$RUN"
```

用 `--profile full` 单独执行完整设备的两轮重建对照。其他选择为 empty、no-git、no-rg、old。每轮从新设备启动，使用真实 SSH 与原生 CLI。tmux 只用于在隔离客户端驱动 130×40 终端。测试结束后删除容器和设备访问私钥，保留带容器 ID 前缀的目录、device.json、状态 JSON 与终端记录。失败时先查看对应 probe 目录。不要发布整个运行目录。

需要逐步排查时，在新的 RUN 中依次执行下列命令。probe 需要初始设备，已经连接过的设备须先 destroy 再 create。创建过程中断时，若已生成清单也可用 destroy 回收。不要并发操作同一 RUN 下的同一配置。

```sh
python3 scripts/server-lab/devices.py create "$RUN" full
python3 scripts/server-lab/devices.py verify "$RUN" full
python3 scripts/server-lab/probe.py "$RUN" full
python3 scripts/server-lab/devices.py destroy "$RUN" full
```

仅允许对已登记设备执行操作。身份校验失败时保留现场，核对容器完整 ID、名称、标签、回环端口和主机公钥。不要把日常服务作为替代目标。

## Linux 变体

沿用上面的 RUN 和 amd64 客户端。默认 baseline 仍只运行原来的五种配置。只读和限额设备用同一份 amd64 程序。前者将 tester 的 repo 权限设为 0555，后者仅给 repo 分配 1 MiB tmpfs。两者都尝试上传 2 MiB 文件，检查错误提示、隐藏文件清单、样例哈希和重连。

```sh
python3 scripts/server-lab/baseline.py "$RUN" --profile readonly
python3 scripts/server-lab/baseline.py "$RUN" --profile quota
```

Alpine 使用已校验的 Linux musl 可执行文件。将 x86_64、aarch64 两份程序分别放在 RUN 下的 herdr-x86_64、herdr-aarch64，保留各自 BUILD.txt、归档校验和与提交信息。运行 ARM64 前确认宿主已经启用 qemu-aarch64。缺少模拟后端时记录为未验证，跳过 ARM64 镜像构建和运行。不要修改宿主 binfmt 配置。

```sh
docker build --platform linux/amd64 -t herdr-lab:amd64 - < scripts/server-lab/Dockerfile.alpine
python3 scripts/server-lab/baseline.py "$RUN" --profile alpine
docker build --platform linux/arm64 --build-arg BASE=arm64v8/alpine:3.23 -t herdr-lab:arm64 - < scripts/server-lab/Dockerfile.alpine
python3 scripts/server-lab/baseline.py "$RUN" --profile arm64
```

device.json 记录宿主 CPU、镜像平台、程序 ELF 架构和运行方式。客户端始终使用 herdr-lab:linux。ARM64 结果仅代表 QEMU 用户态模拟下的功能兼容性。

## 自动验收与生命周期接口

在新的私有 RUN 下准备前述 herdr、old-herdr、可选的两份 musl 程序和对应镜像。运行期间不要并发修改同一设备。矩阵依次跑五种基线和可用的变体，遇到未回收资源则停止。完整设备重建两次，比较样例、版本、哈希和协商结果。

```sh
python3 scripts/server-lab/matrix.py "$RUN"
```

### 生命周期独立验收

`lifecycle.py` 是阶段 8 的独立自动化验收，仅覆盖 Linux amd64 的一次性
`empty` SSH 设备和同一 Docker 客户端中的本地 disposable guest。它不读取真实
SSH 配置、不挂载宿主目录、不连接日常服务，也不执行卸载；设备身份由
`devices.py` 生成，脚本在 `finally` 中调用 `destroy`。被测文件必须是
`RUN/herdr`，而不是安装目录中的程序。

脚本先对空设备执行只读 `status` 并确认 `Herdr not found`，再在真实 130×40
tty 中用普通 `herdr --remote ALIAS` 确认首次上传。它核对
目标 `.herdr/packages/installed/<version>/herdr` 的 SHA-256、运行状态、重连时
没有替换，以及原生 `--remote ALIAS server stop --all` 连续两次后的重连。随后
它用 `uninstall --inspect --json` 和精确的 `--confirm` 摘要卸载程序，确认缺失后
重装，再用独立的 `--confirm-data` 摘要清除数据；迁移源和 repo 样例保持不变。
无宿主挂载的客户端 guest 还核对默认 `~/.herdr`、迁移拒绝后的重复启动免问，
以及显式独立 `HERDR_HOME` 接受迁移时的源文件摘要和内容保持不变。

```sh
python3 scripts/server-lab/lifecycle.py "$RUN"
```

可选地，在同一份已核对的 `empty` 设备中再创建隔离的非 root `tester2`，
使用同一份设备授权密钥和独立 SSH 配置，核对两个用户各自的默认与显式
`HERDR_HOME` 迁移记录：

```sh
python3 scripts/server-lab/lifecycle.py "$RUN" --two-users
```

该选项只允许 `devices.py create "$RUN" empty` 的一次性设备，默认矩阵和
其他 profile 不受影响。

当前明确未覆盖：Windows、macOS、非 amd64 SSH、Full 包离线安装、真实用户数据
和服务。不要把本脚本用于日常安装。仅验证脚本的纯辅助函数时可使用
`--self-test`，该模式不启动 Docker、SSH、tmux 或 Herdr。

只重新核对本次归档并生成报告时执行下列命令，不连接设备。缺失或损坏的证据记为 unknown。基线缺失、失败或未知会返回非零退出码。可选设备未运行不导致 Linux 基线失败。

```sh
python3 scripts/server-lab/matrix.py "$RUN" --report-only
```

- `matrix/report.json` 的 schema 为 1。按 results[].profile 查找设备，读取 status、reason、cleanup、archives、attempts 和 reproduce。每次有效尝试记录平台、样例、客户端及服务版本和程序哈希、端点代际、兼容性与能力。server_sha256 来自目标安装文件。
- passed 表示场景满足预期，failed 表示检查失败，not_run 表示没有运行，unknown 表示证据不足。单项能力 available 表示已声明可用，unsupported 表示明确不支持，unknown 表示未报告。旧服务可在文件能力未知时通过终端兼容检查。
- `matrix/report.md` 提供摘要。原始日志、SSH 配置和设备目录仅供本次运行排查。只分享经过筛选的两份报告。Windows x86_64 和 macOS ARM64目前仅保留未运行条目，没有 VM 驱动。
- 生命周期场景可用 devices.py create 获取清单，verify 核对身份后用设备 config 和 alias 连接。完成后在 finally 中 destroy。不要将身份校验失败的目标交给安装脚本。仅对已结束的探测执行回收。设备容器已删除而归档中断时可重试 destroy。报告中 cleanup 表示运行结束时的检查结果。

独立验证中断回收时运行以下命令。它在 RUN 下新建设备和对照设备，终止自己的探测进程，核对客户端容器、设备密钥和对照设备身份。原始输出应保存在运行目录。

```sh
python3 scripts/server-lab/recovery.py "$RUN"
```

## 宿主对照和虚拟机准备

matrix.py 在设备创建前和结束后比较 lab-aio 的日常 Herdr 安装、配置、状态、样例目录，以及当前用户 herdr 和 herdr-dev 的进程号和启动时间。范围见 host_state.py。普通文件比较内容、权限与属主，符号链接只比较链接目标字符串。工作区内的配置和状态目录另行遍历。报告只保留分组结果，未保存文件内容、进程号或命令行。两次采样之间的瞬时变化无法检出。并行使用日常会话也可能带来差异，遇到 changed 先排查，禁止自动覆盖日常数据。缺少宿主对照的旧报告仍可读取，重新生成时宿主结果为 unknown，命令退出非零。

使用已归档的 0040 安装包时，将 Windows x86_64 ZIP、macOS ARM64 tar.gz 和对应 .sha256 放进 RUN 下的 dist。离线核对 BUILD.txt、PE 与 Mach-O 架构、ConPTY 清单和载荷摘要。

```sh
python3 scripts/server-lab/vm_artifacts.py "$RUN/dist" > "$RUN/artifacts.json"
```

该检查只读取安装包。系统版本、SSH、终端和快照恢复需要在实际设备上验证，未接入的设备保持 not_run。

### 可还原设备接入条件

- Windows 需要独立 x86_64 系统盘、安装来源、虚拟机 UUID、干净快照名、专属普通账号及 SSH 主机公钥指纹。核对设备无日常目录共享，限定实验网络。只恢复清单指定的实验实例。不得直接启动原始系统盘或恢复用户日常虚拟机。
- macOS ARM64 使用独立虚拟机，记录宿主 CPU、来宾 CPU、系统版本、快照和专属 SSH 身份。低风险独立账号检查不覆盖替换和卸载。
- 接入后先核对目标身份、初始样例与安装清单，用原生 status 记录启动前状态，再连接。Windows 核对 PowerShell、ConPTY 调整大小、中文和带空格的路径。macOS 核对 PTY、文件与搜索。两端执行上传下载摘要比对、断线重连和快照恢复后的样例及安装比对。真实运行证据齐全后再更新对应平台状态。

### lab-aio 的 Windows 磁盘隔离检查

在安装 Windows 前可以独立检查 QEMU、KVM 和 UEFI 变量恢复。以下命令使用 RUN 内新建的 32 MiB 测试盘，不连接网络，不挂载宿主目录，不需要安装介质。

```sh
python3 scripts/server-lab/kvm_check.py "$RUN" > "$RUN/kvm.json"
```

脚本通过 QMP 核对临时虚拟机 UUID、KVM、运行状态和可写磁盘。QEMU 退出后，通过 qemu-io 修改差分盘中的测试块并修改独立的 UEFI 变量副本。重建后核对初始内容，检查基盘和原始变量文件的 SHA-256 及宿主状态。此处 windows 保持 not_run。

以后接入实际设备时，vm_disk.overlay(run, base, variables) 仅接受专属私有 RUN 内的独立 qcow2 和配套变量文件。拒绝符号链接、多重硬链接、已有后端链和外置数据。只将返回的磁盘和变量副本交给该次虚拟机，在退出上下文前先关闭虚拟机并等待进程结束。实际设备还需单独隔离 TPM 等持久状态，完成来宾系统和样例恢复检查。

在完成 full 两轮并生成矩阵记录后，可用以下命令验证报告的失败处理。脚本只修改临时副本，检查摘要损坏、第二轮失败、宿主记录损坏和敏感诊断过滤。输出中的失败示例属于副本，最后一行应为 `Report checks passed`。

```sh
python3 scripts/server-lab/check_report.py "$RUN"
```

### 来宾 SSH 身份预检

仅在已核对虚拟机 UUID、系统来源、隔离磁盘、干净快照与共享目录的情况下执行。预检使用独立私有 RUN，避免将长期存在的接入密钥混入矩阵运行目录。每个设备使用一个本地普通账号 tester。主机短名须为 herdr- 加 4 到 9 位小写字母或数字。将该设备的 SSH 端口单独转发到 lab-aio 的回环地址，预检不读取日常 SSH 配置。

以下示例以 Windows 和已转发的 22222 端口为例。可将平台替换为 macos-aarch64。在 lab-aio 上创建实验密钥，输出只有公钥。

```sh
python3 scripts/server-lab/guest_identity.py "$RUN" windows-x86_64 init
```

通过虚拟机控制台把该公钥添加到实验账号。在控制台取得来宾的 Ed25519 SSH 主机公钥，保存在 lab-aio 的 `$RUN/windows-x86_64/host.pub`。不要从未验证的网络连接获取信任依据。用实际主机名和转发端口替换示例值。

```sh
python3 scripts/server-lab/guest_identity.py "$RUN" windows-x86_64 check herdr-win01 22222 "$RUN/windows-x86_64/host.pub"
```

首次检查固定主机公钥，后续不允许替换。Windows 检查本机普通账号、64 位进程与操作系统架构。macOS ARM64 检查普通账号、系统架构和硬件能力。输出中的 identity 只代表 SSH 端点及来宾身份，无法证明宿主硬件、共享设置或快照状态。该命令不安装或启动 Herdr，也不将矩阵结果改为通过。测试结束后恢复快照或撤销实验账号公钥，关闭转发，清理对应 RUN 下的专属 key，禁止发布该目录。

### Windows 离线工具盘

当来宾安装映像没有 sshd.exe 时，可在 lab-aio 制作只读工具盘。先执行上面的 windows-x86_64 init。准备已核验的 0040 Herdr Windows ZIP 及其校验文件到 RUN/dist，并将以下原始压缩包放入 RUN/media。

- [OpenSSH-Win64.zip，10.4.0.0p1-Preview](https://github.com/PowerShell/Win32-OpenSSH/releases/tag/10.4.0.0p1-Preview)
- [MinGit-2.56.1.2-64-bit.zip](https://github.com/git-for-windows/git/releases/tag/v2.56.1.windows.2)
- [ripgrep-16.0.0-x86_64-pc-windows-msvc.zip](https://github.com/BurntSushi/ripgrep/releases/tag/16.0.0)

```sh
python3 scripts/server-lab/windows_media.py "$RUN" "$RUN/dist"
```

需要 genisoimage、isoinfo 和 ssh-keygen。制作前检查本轮密钥配对、工具摘要及 Herdr 构建与 ConPTY 载荷。仅写入四个 ZIP、tester.pub 和 SHA256SUMS，逐文件回读成功才发布 RUN/tools.iso。已存在的 ISO 不会被替换。仅作为独立实验来宾的只读光盘挂载，本步骤不安装软件或接受任何系统许可。更换密钥后应在新 RUN 重新制作工具盘。

### Windows 原生连接验收

在 lab-aio 上使用 herdr-lab:linux 客户端和一次性 KVM 差分盘。此探针针对 Windows 0040。仅对已经核验的 herdr-win01 运行，端口固定为 127.0.0.1 的 49272。先按上文固定主机公钥，并确认 tester 的正常 PATH 可找到带 ConPTY 的 herdr.exe。将本轮 Linux 客户端放入 RUN/herdr。来宾的 tester 主目录下需有 repo 目录，内含 UTF-8 无 BOM 的 `中文 空格.txt`，内容为 `path sample`，末尾没有换行。关机保存系统盘、OVMF 变量与 TPM 状态后再启动差分盘。

先检查来宾的只读状态。0040 在 Windows 上未声明 detached_server_daemon，冷启动可能断开。在单独终端用已固定公钥的 SSH 连接保持前台服务，探针会拒绝重启已有服务。已从控制台核对公钥并通过 guest_identity.py check 后执行以下命令。

```sh
ssh -F /dev/null -T -p 49272 -o BatchMode=yes -o IdentitiesOnly=yes -o IdentityAgent=none -o StrictHostKeyChecking=yes -o HostKeyAlias=herdr-win01-windows-x86_64 -o UserKnownHostsFile="$RUN/windows-x86_64/known_hosts" -i "$RUN/windows-x86_64/key" tester@127.0.0.1 "herdr server"
```

在另一终端运行探针。

```sh
python3 scripts/server-lab/windows_probe.py "$RUN"
```

结果保存在 RUN/windows-x86_64/probe-*。查看 transfers.json 区分原生下载失败、未提供原生上传和 SFTP 双向哈希对照。探针完成不表示所有原生能力均通过。SFTP 会上传随机命名的 roundtrip 文件。结束后关机，从原始三份状态重新启动，核对文件清单、摘要和服务状态。报告不含 SSH 私钥，整个 RUN 含私钥，不能发布。

## macOS ARM64 虚拟机

在已确认 Sonoma 许可的 Apple Silicon Mac 上串行运行。使用权限为 700 的独立目录，禁用目录共享。为每轮实验分配单独的 TART_HOME，禁用自动清理，保留足够空间容纳写时复制后的差异。镜像、转发配置和密钥不入库。

在 lab-aio 上运行 `python3 scripts/server-lab/guest_identity.py "$RUN" macos-aarch64 init`，只将输出的公钥写入 Mac 实验目录的 tester.pub。将经核验的 0040 ARM64 文件放在该目录的 herdr.arm64。以下命令从 Mac 实验目录执行，使用已验证的 Tart 2.43.0 和独立的 macos_guest.sh 副本。

```sh
export TART_HOME="$PWD/state" TART_NO_AUTO_PRUNE=1 TART_NO_TELEMETRY=1
t="$PWD/tart.app/Contents/MacOS/tart"
"$t" clone ghcr.io/cirruslabs/macos-sonoma-base@sha256:e2ebdfc4d354b336fe00d729c11a8136a019b8046f41cc183a2fe51b85d18f49 herdr-verified
"$t" set herdr-verified --cpu 2 --memory 4096
"$t" run herdr-verified --no-graphics --no-audio --no-clipboard --no-usb-accessories
```

Sonoma 宿主使用默认 NAT，不启用桥接。Tart 2.43.0 的 `--net-host` 需要 macOS 26。另开同目录终端，沿用上述环境变量和 t。仅在首次开机时配置来宾，等待 Guest Agent 就绪。

```sh
"$t" exec -i herdr-verified sudo -n /bin/bash -c "$(cat macos_guest.sh)" lab herdr-mac01 <tester.pub
"$t" exec -i herdr-verified sudo -n -u tester /bin/bash -c 'set -eC; cd /Users/tester; cat >herdr; chmod 755 herdr; shasum -a 256 herdr repo/README.md; ./herdr --version' <herdr.arm64
"$t" exec herdr-verified sudo -n cat /etc/ssh/herdr_lab_ed25519.pub >host.pub
"$t" exec herdr-verified sudo -n /sbin/shutdown -h now
"$t" list
```

确认 stopped 后执行 `"$t" clone herdr-verified herdr-work`。沿用 run 参数启动 herdr-work，使用 `"$t" ip herdr-work` 查询地址。将上一步从来宾控制台取得的 host.pub 在 lab-aio 保存为 `$RUN/macos-aarch64/host.pub`。通过 Mac 将 lab-aio 的 127.0.0.1:49273 转发到来宾的 22 端口。不要在局域网监听。对工作副本执行以下检查。

```sh
python3 scripts/server-lab/guest_identity.py "$RUN" macos-aarch64 check herdr-mac01 49273 "$RUN/macos-aarch64/host.pub"
python3 scripts/server-lab/macos_probe.py "$RUN"
```

检查 probe-*/result.json 的两次连接、服务器启动标识、shell PID、TTY、文件预览、字面搜索和停止状态。只在工作副本写入标记，关机后从基线重新克隆。再核对标记消失、主机公钥、二进制和样例摘要。结束时关机并关闭本轮转发。

## 仅密码 SSH 验收

只在 lab-aio 的隔离工作区执行，按本文开头准备私有 RUN 和同一份 Linux amd64 程序。每次创建新设备和客户端，使用原生 OpenSSH，关闭 agent、公钥认证和连接复用。设备密码随机生成，仅在内存中传递。检查首次主机指纹、拒绝后无记录、确认后密钥匹配、只读 status 对未知与变更密钥的处理。密码登录后，核对服务端成功认证次数并在远端终端输出主机名。

```sh
python3 scripts/server-lab/single_ssh.py "$RUN" --baseline
python3 scripts/server-lab/single_ssh.py "$RUN"
python3 scripts/server-lab/single_ssh.py "$RUN" --profile empty
```

基线设置 HERDR_REMOTE_POSIX_SINGLE_SSH=0，使用旧连接路径。若第一次密码登录成功后再次要求认证，输出 repeated_prompt 并停止。其余两条命令使用默认单连接路径，要求只出现一次密码提示且仅有一次成功认证。empty 还要求安装前明确确认。每次运行结束销毁测试容器并回收设备私钥。证据只适用于实际运行的客户端与目标平台。

在 full 设备上单独核对公钥加密码的双因素认证与断线后的独立重连：

```sh
python3 scripts/server-lab/single_ssh.py "$RUN" --mfa-reconnect
```

该模式在一次性客户端内生成私钥，仅将公钥交给设备。首次进入远端终端后，记录 shell PID 并设置随机 shell 变量，在客户端容器内中断唯一的 SSH 进程。观察到断线后重新启动 Herdr，要求新的连接再次完成两项认证，并在同一 PID 的 shell 中读回原变量。脚本核对 sshd 日志中的公钥和密码成功次数。此处验证手动重连，不代表自动重连或其他 MFA 方式。

以下模式各自创建新客户端与设备，请在同一 RUN 中串行运行。保留 summary.json，并确认回收成功。

```sh
python3 scripts/server-lab/single_ssh.py "$RUN" --auth-checks
python3 scripts/server-lab/single_ssh.py "$RUN" --timeout-check
python3 scripts/server-lab/single_ssh.py "$RUN" --key-agent
python3 scripts/server-lab/single_ssh.py "$RUN" --saved-check
```

依次覆盖信任及认证失败、保持密码提示不作答、临时加密密钥和 agent、已保存机器与运行中服务。超时模式将隔离 sshd 的登录宽限设为 180 秒，以区分客户端 120 秒期限。保存机器场景先回读目录和运行中服务能力，再验证只有一次登录且真实 Shell 可用。不要在个人 SSH 配置或现有服务上重放这些故障。

工作区集成检查使用相同的私有 RUN 和候选，每次独立创建设备。用实际快照标识替换 REV。将 ssh 换成 local 可核对本地服务，copy-menu 和 copy-drop 仅用于 local。

```sh
python3 scripts/server-lab/workspace_integration.py "$RUN" --revision "$REV" --endpoint ssh --scenario hardlink-acl
python3 scripts/server-lab/workspace_integration.py "$RUN" --revision "$REV" --endpoint ssh --scenario shell-gif
python3 scripts/server-lab/workspace_integration.py "$RUN" --revision "$REV" --endpoint local --scenario copy-drop
```

copy-drop 重放终端收到的路径，不能用于证明桌面文件管理器已正确发出事件。图片检查使用终端画面和合成文件，检查 Kitty 传输时还需单独核对协议。

### Windows 双向验证

旧版 Windows 目标使用 windows_probe.py 的 --client 参数可指定私有实验目录内另一份 Linux 候选。保留 RUN 的已核验来宾身份。查看 transfers.json 中的原生下载、上传、重连、进程和 SFTP 对照，分别报告。

反向验证可用 windows_client_status.py。仅适用于脚本中已固定公钥的 herdr-win01 一次性差分盘和普通 tester，要求新建的 .ssh 目录中没有 config，并在用户目录的 h1226-2 子目录放置候选。核对镜像和转发所有权后在 hack4fun 运行。脚本创建独立 Linux full 目标，来宾生成专用临时密钥，检查结束后必须丢弃差分盘。不要在个人机器上使用。

```sh
python3 scripts/server-lab/windows_client_status.py "$RUN" --folder h1226-2 --windows-sha256 "$WINDOWS_SHA256" --linux-sha256 "$LINUX_SHA256"
```

Windows 本机粘贴探针位于 scripts/windows_input。用独立的 x64 Windows PowerShell 进程执行 isolated_paste.ps1 -ExePath 后跟绝对候选路径。追加 -Bundled 可验证带有仓库固定摘要的配套 ConPTY。每次只创建自己的控制台、Job、配置和合成接收程序。先看对照组的宿主投影，再看接收端全文和显式 Enter。宿主丢字、正文不匹配和原始混合报告未送达均应如实保留。

### 选择最短的有效验收路径

- 调试 Windows 双重定向时，沿用上面的独立来宾和两端摘要，给 windows_client_status.py 加 `--quick`。它只跑未知密钥、变更密钥、合法密钥三项，报告应有 `scope=quick`、`actual_checks=expected_checks=3`，控制台和原生 SSH 对照标为未运行。保留信任材料、服务未启动和诊断文件回收检查。需要覆盖控制台、参数顺序、连接选项或交付新 SSH 候选时，去掉该开关跑默认 9 项。已确定需要完整矩阵时可直接跑完整矩阵。
- 只变更外层终端或运行库时，核对已有二进制与随包文件摘要，复用同一个合成样本。先读 control 记录，再判定 Herdr 接收端全文。外层已丢字时保留失败证据，单独报告随包链路。
- 只排查原生图片 CoW 时，先在实际容器 /var/tmp 内对两个新文件验证非空数据的 `cp --reflink=always` 和 `cmp`。不支持时换用隔离的可克隆文件系统。复用对应源码和摘要的优化测试程序，执行 `"$TEST_BIN" --exact server::headless::tests::native_graphics::native_file_render_scale_profile --ignored --nocapture --test-threads=1`，核对命中一项且 1 与 15 窗格都出现 source_retention=true。涉及渲染路径变化时按项目要求跑规模比较。
- 每次远程快照都要在下一次同步前取回需要的产物。记录源码清单、测试程序摘要、运行环境和命中数。只有环境或脚本变化的复测可以直接复用相同产物。共享行为变化按仓库规则扩大验证。

需要同时构建 Windows 主程序和单元测试程序时，在已配置 MSVC SDK 的同一个远程 hako 快照中使用以下参数。Cargo 为集成测试目标同时生成主程序，避免在两个交叉构建进程中反复生成临时 libc 配置和构建原生库。确认日志中的测试程序名和主程序摘要，分别取回。此命令仅构建，不能计为执行了 CLI 测试。

```sh
python3 scripts/windows_cross.py build -- cargo test --locked --target x86_64-pc-windows-msvc --no-run --bin herdr --test cli -j 1
```
