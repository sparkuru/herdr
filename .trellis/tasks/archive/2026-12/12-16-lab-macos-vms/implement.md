# 实施顺序

1. 检查 ssh -o BatchMode=yes -o ConnectTimeout=5 lab-aio true 和 mba，核对磁盘与宿主基线。在 lab-aio 的独立工作区检查复用脚本。
2. 核对 Apple 恢复镜像及授权、工具签名和远程图形控制条件。优先准备 ARM64，记录安装与启动状态。系统许可由用户决定。
3. 用 scripts/server-lab/guest_identity.py 核验实验来宾身份。运行原生状态、连接、PTY、Files、搜索、重连及关机克隆恢复。保存对照哈希。
4. 独立检查 Intel 引导前提。条件具备后尝试完整开机并执行相同验收。若受阻，记录最后启动阶段与所缺资源。转译试验只作补充。
5. 核对宿主、会话、磁盘与残留。用 git diff --check 和 task.py validate 检查交付记录。仅归档有验收证据的范围。

## 实施记录

用户确认已同意 Sonoma 许可。2026-12-16 使用 wkyuu@mba 的私有工作区 herdr-macvm.3eudQstz，lab-aio 使用 macvm-DZBRx50o。取得并验证 Tart 2.43.0 的发布摘要、签名和独立 TART_HOME。Cirrus Labs Sonoma base OCI 清单固定为 sha256:e2ebdfc4d354b336fe00d729c11a8136a019b8046f41cc183a2fe51b85d18f49。压缩层 22563882329 字节，虚拟磁盘 50000000000 字节。禁用自动清理，不导入个人 SSH 配置。系统恢复与测试结果分开登记。

[Rosetta 补充](research/rosetta.md) 通过。仅作 0040 Intel 应用兼容性证据。

## ARM64 实测

原始 clone 在第 84 层超时。保留临时磁盘的 APFS 克隆，按固定清单补齐未完成层。验证全部 94 个解压后磁盘层及 config、NVRAM 摘要后导入 herdr-verified。Tart 的 --net-host 要求 macOS 26，实际采用默认 NAT，关闭音频、USB 配件、剪贴板和图形显示。无共享目录。Intel 在 ARM64 运行期间处于 paused。

Sonoma 14.8.7 23J520，VirtualMac2,1，2 核，4096 MiB，arm64。为 herdr-mac01 创建非管理员 tester，加入 com.apple.access_ssh。使用新生成的 Ed25519 主机密钥，只允许 tester 公钥认证。通过 Guest Agent 固定主机公钥。0040 的 SHA-256 为 4dc042cb323e1bd23885b67baf6b00505b0644d2658fc783406be21a9a384881，README.md 为 f0077f68c5bf3120463987b41952730b185e025d6a9d0110061be74606aec262。

正常关机并克隆 herdr-work。lab-aio 经两段仅监听 127.0.0.1 的 SSH 转发验证身份和运行探针。命名服务启动前后均为 not_running。两次独立连接的 boot 为 632-1797407475355718000，shell PID 649，PTY /dev/ttys000，端点代次 1。List、Read、SearchLiteral 都通过，README.md 第 1 行命中 RemoteDemo。Git 能力已声明，search 为 false，literal_search 为 true。确认 tester 写入 repo/discard 后关机，删除本轮工作克隆。

从关机基线重新克隆 herdr-restored。确认 discard 不存在、两个摘要和主机公钥一致，重新通过固定公钥的 SSH 身份检查。关机、回收副本和回环转发。最初宿主留样跨越了日常安装文件变更时间 14:48:17 和日常进程启动时间 14:49:32，均早于来宾首次启动，无法用这组数据证明宿主全程不变。以新留样独立克隆 herdr-audit 并重复开机、核对和关机。安装、配置、状态、数据、SSH 配置摘要及 Herdr PID 列表前后逐字节一致。已回收审计副本，仅保留关机基线。

## 交接

2026-12-16 按用户要求停止 Intel 尝试。完整桌面未启动，详情见 [Intel 安装记录](research/intel.md)。工作提交 bf4b26c8。lab-aio 上完成 Bash 语法、ShellCheck、内嵌 C 语法、Python 探针和真实 SSH 验收。未改产品代码，未跑 Rust 全量套件。

mba 保留 ~/herdr-macvm.3eudQstz 下的 tart.app、state/vms/herdr-verified 和 intel/sonoma.raw、intel/vars5.fd、恢复介质及日志。原盘为安装准备阶段的 64 GiB 稀疏盘，不能作为可启动基线。ARM64 基线实际约 27 GiB，Intel 目录约 15 GiB。启动 ARM64 工作副本的步骤见 [实验室指南](../../../../../scripts/server-lab/README.md#macos-虚拟机)，使用已有基线时跳过镜像拉取和首次配置。

lab-aio 的 /opt/herdr-workspace/lab/macvm-DZBRx50o 保留 Apple 安装包和 ARM64 探针报告，含设备私钥，不要发布。停止 QEMU 和本轮保活进程，卸载 UTM 只读卷，移除临时镜像、重复安装包、下载分块和缓存。确认 Tart 仅列出 stopped 的 herdr-verified，Intel 转发端口未监听。mba 空闲从 48 GiB 增至 70 GiB。
