# 交付计划

1. 实施前确认设备归属和可用架构。检查 lab-aio 可用性，保护 /opt/herdr-workspace 下已有目录。首期仅 Linux amd64。
2. 建立设备清单与隔离检查，再接入 Docker 基线。用 herdr --remote <实验别名> status 检查启动前后差异，用 herdr --remote <实验别名> 完成连接。验证重置后结果可复现。
3. 后续分开安排模拟与原生 VM。跨目标构建、宿主安装和设备配置留待对应阶段授权。没有设备时保留未验证状态。
4. 逐项汇总并校验报告，核对宿主和日常服务无变化。完成各子任务的验收后再汇总父任务。

## 2026-12-15 第一阶段实测

lab-aio 实际主机 hack4fun，Linux x86_64，Docker。运行目录 /opt/herdr-workspace/lab/run-USBROeLL。入口见 scripts/server-lab/README.md。原生客户端在独立容器内用 tmux 驱动，独立 SSH 别名、默认会话。没有操作日常 Herdr 服务，未逐文件审计宿主配置。未做本机人工交互或插件验收。

- 当前构建基于 3ec1b9070773b38db20c22d2abde469f87fa7a18 加当时未提交源码，首次构建遇到 transfer.rs E0373，重新同步已修正的 src 后通过。运行目录 src 保留实际快照。herdr 0.9.5，SHA-256 b8a3676fc780271804fbe14766232a308335dbba0f4f639c4b74fad26317a6e3。
- 旧版为 e4d85317ae305b160e4962fa08b3a19f717fbf86，herdr 0.9.5，SHA-256 7e0a1e00779fa8c47964ac05f18e412ab2d298e1b8f5f9dd0a4751c8e77ad38a。均用 hako cargo build --release --locked 构建。
- 五种配置分别运行 baseline.py --profile，结果见 *.result 和下列目录的 probe-*。已安装设备启动前 status 报告未运行，能力未知。连接和重连均核对终端主机名、运行状态、二进制哈希。
- full-288260577d84、full-8a2e39da0330 两轮均通过。样例四文件哈希一致，Git 三类变更、Files、README 预览、RemoteDemo 搜索 4 行 3 文件、下载再上传哈希一致。plain 在准备时验证非仓库和搜索。
- empty-3251bb1c956e 的 status 返回未安装，首次连接明确指定本次构建并通过原生安装确认，重连复用。no-git-25fe42c2924a 只缺 Git，no-rg-7188d06db8ea 缺 rg 搜索且保留 literal_search。old-50e54c3a7e39 未报告 workspace_files，终端仍可用。降级主要按 status 和终端输入验证，未逐个点击不可用动作。
- py_compile、身份拒绝、日常别名拒绝、端口拒绝、重复销毁通过。调试阶段 SSH 文件属主不匹配已在客户端容器内修复。设备和客户端容器、实验私钥及构建缓存已清理。保留镜像 herdr-lab:linux、源码、二进制及诊断记录，运行目录约 480 MiB。
- 后续阶段 3–6 未执行。父任务保持进行中。

## 2026-12-16 子任务 3

lab-aio 实际主机 hack4fun，Linux x86_64。证据目录 /opt/herdr-workspace/lab/variants-v9muyQkk。沿用第一阶段客户端 0.9.5，SHA-256 b8a3676fc780271804fbe14766232a308335dbba0f4f639c4b74fad26317a6e3。没有重新编译、修改宿主 binfmt 或替换日常安装。

- Alpine 3.23 两台设备使用 dist/0040-446bbc27 的已校验 musl 产物。BUILD.txt 指向 446bbc278661e7e1a1be30c5151541bc3d995aac，运行版本 v0.9.5-sparkuru-patch-v0.4.0(0040)。amd64 原生容器 alpine-8c227d25c7f7 的程序 SHA-256 为 80939088f0f0cdd98649318e04f03a94271696400a36cf89a6c68e3eedf3d67d。ARM64 模拟容器 arm64-1c087e66e9d2 为 39a7e37168d345a58a88271f299e10b8ecb7fd6d7e7ec93613ce66c5e6049ab8。首连与重连均记录到 QEMU server PID 3625324。两端通过 status、终端输入、Files、Git、预览、搜索、双向传输哈希与重连。未验证 ARM 真机性能。
- readonly-aa2e2b28a2a4 和 quota-b8e25c8599e4 使用 0.9.5。2 MiB 上传分别触发 Permission denied 和 No space left on device。上传前后含隐藏项的目录列表和三个样例文件哈希一致，重连通过。
- 初跑已纠正 Docker tmpfs 元数据读取位置和 Alpine 提示符匹配。Python 编译检查通过，容器及实验私钥无残留。保留两份镜像及约 120 MiB 运行目录。
- lab-aio 的 libvirt 系统和会话清单均为空。未验证 Windows 或 macOS。跨平台汇总待实施。

## 2026-12-16 子任务 6

lab-aio（hack4fun）运行目录 /opt/herdr-workspace/lab/matrix-TrBOr1by。复用前述四份已按哈希核对的程序。通过 matrix.collect 顺序执行，再用 matrix.py --report-only 验证证据并输出报告。九种 Linux 配置共十次通过，full 两轮状态一致。所有已运行服务协商端点代际 1。Windows x86_64、macOS ARM64 和 Intel 均为 not_run，尚无可还原 VM 或设备驱动。没有验证这些平台的实际行为。

- matrix/report.json 的 SHA-256 为 56558f8e170ae624939a6d7507a43ec7101be7f75cd32ba80b7317b9657021d3。matrix/report.md 为 3d2ae44abdf6c63da06a731681ffcf094c1b0362d0e664535b96dcd3430cedee。两份已同步到本地 .local/server-lab/matrix-TrBOr1by 并核对。
- Python 编译检查通过。recovery.py 终止自己的探测进程后，孤立客户端及密钥已回收，对照设备仍通过身份校验。另用临时证据副本检查删除容器后恢复归档、第二次尝试失败仍保留首轮、错误状态不泄露诊断和证据损坏时返回 unknown。结束时未发现实验容器和访问私钥。
- 生命周期设备与报告接口见 scripts/server-lab/README.md。尚未审核日常配置及数据逐文件前后差异，父任务继续保留。libvirt 系统和会话均未登记虚拟机。

## 2026-12-16 宿主对照与子任务 4、5 准备

lab-aio（hack4fun）在 /opt/herdr-workspace/lab/audit-8hoWBDTb 用 matrix.py 直接运行九种 Linux 配置，共十轮通过。宿主安装、配置、数据、样例、当前用户 Herdr 进程身份五组前后相同。对照范围见 scripts/server-lab/host_state.py，无法排除采样间的临时变化。无实验容器和私钥残留。损坏、缺失和格式错误的宿主记录均显示 unknown，已在独立临时目录验证。报告与安装包清单已复制至 .local/server-lab/audit-8hoWBDTb 并核对 SHA-256。

- report.json 为 7d5bf99682f5faedb67ac72c39655be6a79a4a8a4601cc5de96b88901f2e577d。
- artifacts.json 为 5219d3a45705b3282d0327b116b458879b7b0284e838feb6e02f05e167eefb1f。提交 446bbc278661e7e1a1be30c5151541bc3d995aac 的 Windows x86_64 ZIP、macOS ARM64 和 Intel tar.gz 均已按归档校验和、BUILD.txt 和程序架构核验，Windows 另核对 ConPTY 载荷清单和哈希。
- lab-aio 有可访问的 KVM，但 libvirt 系统与会话无实例，default 存储池无卷。/opt/herdr-workspace 和 /srv 检查范围内未发现系统介质。缺少已授权的 Windows 系统盘或独立虚拟机，以及 Apple 硬件上的可还原 macOS 设备。安装包校验没有产生系统运行证据，4、5 保留未验收。

## 2026-12-16 Windows 虚拟化基础设施验证

在 lab-aio 的 audit-8hoWBDTb 下运行 kvm_check.py，QEMU 10.0.13 使用 q35、KVM、OVMF 和临时 qcow2 差分盘。QMP 核对运行中的虚拟机 UUID 73fa124d-d5cc-4cf3-b4c8-3c42c8542d81、加速状态、可写盘，未配置网络或共享目录。进程结束后写入测试块并修改变量副本，重建两者后恢复原值。宿主五组对照无变化。独立负例拒绝符号链接、有后端链及外置数据的磁盘，模拟异常退出后无差分盘或变量副本残留。证据见 kvm.json。未启动 Windows，未测试 ConPTY 或实际系统快照恢复。

## 2026-12-16 提交与阶段归档

实验室实现提交 8f2e14a1。lab-aio（hack4fun）在 /opt/herdr-workspace/lab/check-YyMFyHw5 使用 3ec1b907 的应用源码与提交中的实验室脚本。14 个脚本、镜像定义和说明文件逐一核对 SHA-256。未包含并行 UI 开发改动。hako 编译 Linux x86_64 release 产物 herdr 0.9.5，SHA-256 d225ac144ada470ec6535c53868746082e16135a8cdda2894750fbdd26b11f0c。

- Linux just ci 使用 remote_status、workspace_files、remote_workspace、remote_file_preview、remote_search 过滤器，格式、Clippy、37 个目标测试、174 个维护测试、hako、6 个界面架构测试和 55 个集成资产测试通过。just docs-contract-test 通过 7 项。仓库未保留上游工作流，5 项发布工作流检查按预期跳过。未运行另 4318 个 Rust 测试和 Windows 交叉 lint。
- matrix.py 实跑 9 种 Linux 配置共 10 轮，全部通过。五组宿主前后对照一致。check_report.py 对 audit-8hoWBDTb 副本的损坏证据与敏感诊断负例通过。无残留实验容器或访问私钥，已清理本轮构建缓存。
- 本地 .local/server-lab/check-YyMFyHw5/ 与远端 matrix/ 的 report.json SHA-256 均为 b92e9679e116fc596c66fe9c1682be1188d2cbb1d6d1442d58e506652d6d4734。report.md 为 86e82a7431f69be8b87c737fa387683319afa2751fbc3c94192d6fa0bbd7353f。
- 按实际验收结果归档 1、2、3、6。Windows 和 macOS 未接入，继续保留 4、5 及父任务。对应系统的运行检查仍为 not_run。

## 2026-12-16 只读来宾身份预检

guest_identity.py 为三种平台提供独立密钥和 SSH 主机公钥固定，限制为实验账号及回环转发端口。lab-aio 的 check-YyMFyHw5 下临时创建隔离 Linux 设备，分别验证三种登记配置的密钥可用、错误系统被拒绝、变更主机公钥被拒绝。Python 编译检查通过。设备和访问密钥已回收，宿主五组对照一致。该负例没有验证 Windows 或 macOS 正向识别，未运行任何真实来宾的 Herdr 验收。子任务 4、5 保持进行中。

## 2026-12-16 Windows 安装介质和离线工具

用户提供 archive/tiny11_202611/tiny11.iso，6387245056 字节。两端 SHA-256 均为 dc4931454eb0aa19bea1bf39550af7d9c6e3f7f04ddbc643bcf16d99fa122a1c，与随附元数据相同。第三方 Tiny11 的 install.wim 标识 Windows 11 Pro x64 en-US 10.0.26300.9457。存在 Windows PowerShell，未发现 sshd.exe。

lab-aio 在 /opt/herdr-workspace/lab/windows-zSb2kBiG 启动无网络、无共享目录的 KVM，UUID 7003ed81-24f8-4bd3-b6ab-8bc893d34c5f。4 vCPU、6 GiB、80 GiB 新 qcow2、独立 OVMF 变量与 TPM。通过只读 ISO 到达 Windows 许可页，未接受条款，未安装系统。已退出并回收运行资源，宿主五项对照相同。许可截图和镜像内英文条款保存在本地 .local/server-lab/windows-zSb2kBiG/。

同一远端目录的 tools.iso SHA-256 为 e788c7f2a41d68de3bb60d6135c898768c43698aa7e0543e635816975df9cd55。已核对 OpenSSH、MinGit、rg 发布摘要、0040 Windows ZIP、ConPTY 和本轮公钥，六个文件全部回读匹配。损坏压缩包、错误公钥、错配密钥对与重复发布均被拒绝。保留实验密钥供后续使用，临时测试密钥已清理。尚无来宾端实际运行证据。

## 2026-12-16 跨平台补充报告

保留既有 Linux 矩阵的运行时快照。下表为其后独立采集的证据。验收对象是测试设施，产品失败项不计为功能通过。

| 设备 | 结果 | 限制 |
| --- | --- | --- |
| Linux Docker 与模拟 | 9 个配置按预期完成 | 详见前述矩阵 |
| [Windows x86_64 KVM](../12-15-lab-windows/implement.md) | 0040 前台服务、SSH、ConPTY、中文预览、重连、SFTP、还原通过 | 冷连接断开，原生下载报 Outside workspace，未提供上传 |
| [macOS arm64 真机](../12-15-lab-macos/implement.md) | 0040 SSH 端点、PTY、文件、搜索、重连与回收通过 | 用户指定 wkyuu 独立命名会话，未测安装替换、卸载和故障恢复 |
| macOS Intel | 未测 | 无原生设备证据 |

Windows 测试期间宿主已有服务保持运行，安装、配置和样例一致。检测清单状态更新及其他构建新增进程单列在子任务中。未干预日常服务。macOS 仅回收本次进程与随机目录，未审计整机。
