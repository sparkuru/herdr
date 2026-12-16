# Research: M1 上启动完整 Intel macOS

- Query: mba 能否通过 QEMU TCG 启动 x86_64 Sonoma 并验收 Herdr
- Scope: mixed，设备清单、引导、安装介质与运行证据
- Date: 2026-12-16

## Findings

- 本任务 prd.md 记录 M1、8 GiB、113 GiB 可用。已查常用位置无 QEMU 或 UTM，仓库 archive 仅见 Windows ISO。未运行来宾。
- [QEMU TCG](https://www.qemu.org/docs/master/about/emulation.html) 支持 x86_64 整机模拟。[Quickemu 的跨架构分支](https://github.com/quickemu-project/quickemu/blob/master/quickemu#L3080) 可供检查 CPU 配置。[OSX-KVM](https://github.com/kholia/OSX-KVM) 使用 x86 硬件虚拟化，其 Sonoma 示例不能证明 M1 纯 TCG 可以启动。
- 从 [Apple 下载完整安装程序](https://support.apple.com/en-us/102662)，按 [Apple 的 Sonoma 安装介质说明](https://support.apple.com/en-us/101578) 创建专用可擦除卷。先确认介质支持 Intel、可取得所需固件和引导配置。ARM64 客体的 IPSW 不能用于这项验收。按 [Sonoma 许可第 2 节](https://images.apple.com/legal/sla/docs/macOSSonoma.pdf#page=2) 保持 Apple 品牌宿主。
- scripts/server-lab/guest_identity.py:15–33 校验 Darwin、普通 tester、Intel 品牌和转译标志。模拟 CPU 品牌可能不匹配，需单独记录；即使匹配也不能证明 Intel 硬件。按 .trellis/spec/trellis-plus/development.md 的 Isolated Server lab 第 7 节，保存宿主架构、QEMU 版本与 TCG 参数、来宾 uname -a、sw_vers、0040 摘要和 SSH 实测记录。

## Caveats / Not Found

未取得 M1 上完整 Sonoma x86_64 纯 TCG 成功引导的可复现证据。当前缺少已核实的 x86_64 模拟器、引导组合和安装介质。先核验启动至恢复系统，再尝试安装。尚未开机记 not_run，实测引导失败记 failed 并保存最后画面。Rosetta 结果分列。

## 2026-12-16 实际启动

后续实测更新上方预研。M1 宿主以只读方式挂载已验证摘要和签名的 UTM.dmg，使用包内 ARM64 版 QEMU 10.0.12 x86_64 softmmu 框架。私有命令行入口调用 qemu_init、qemu_main_loop、qemu_cleanup。仅有 TCG 加速器。Apple 恢复介质经 OpenCorePkg macrecovery 分块校验，BaseSystem.dmg 摘要 591f07a9a4a58d855a2e53b86a5f5da854a250000a66a9382adaf106c20f839b。只读检查确认 14.6.1 23G93，usr/bin/uname 为 x86_64。采用 OSX-KVM 4c378a4b5e0b219783683012bec680325eb40719 的 OpenCore.qcow2，原始摘要 6ed36c0c2a4206ccc695f6b1a734a1cc6f94d288b0517c705d351c63cb92a6f3。仅在 lab-aio 的副本中增加详细引导日志，未在该宿主运行 macOS。

1. Q35、UEFI、4 GiB，无网卡和宿主共享。Haswell-noTSX 到达 OpenCore，识别恢复卷，交给 XNU 后重启。单核禁用重启后捕获 Triple fault。
2. max 模型使用 GenuineIntel family 6 model 60 stepping 3，关闭 la57、x2apic 与 hypervisor。挂载恢复卷后在 xcpm_idle 出现 type 13 general protection。
3. 保留 hypervisor，移除 monitor 指令特性，使用单核。串口记录 Darwin Kernel Version 23.6.0 RELEASE_X86_64，成功挂载恢复系统并进入用户空间。恢复系统启动不代表完整桌面安装成功。

## 恢复环境实测结果

约 13 分钟后进入 macOS Recovery 图形界面。通过 Utilities 打开 Terminal。用独立只读 HFS+ USB 磁盘提供已校验的 0040 Intel 可执行文件，未挂载宿主文件夹。uname -m 返回 x86_64，sw_vers 返回 14.6.1、23G93。执行 /Volumes/HERDR/herdr --version 返回 v0.9.5-sparkuru-patch-v0.4.0(0040)。该测试运行在 x86_64 Darwin 内核上，未经过 Rosetta。

首次启动服务报告 Read-only file system。仅在恢复环境设置 XDG_CONFIG_HOME、XDG_STATE_HOME、XDG_DATA_HOME、XDG_CACHE_HOME 指向来宾 /tmp 下独立目录。testvm 会话服务启动，status 返回 running，平台 macos-x86_64，协议 22，端点兼容，声明文件和纯文本预览可用。缺少 Git 与 rg，报告内置字面搜索。未实测此来宾的远程文件和 SSH 操作。服务停止后正常关闭来宾，确认专属 QEMU PID 文件消失。控制台证据及串口日志保存在 .local/server-lab/macvm-DZBRx50o/intel/，不入库。

## 完整系统安装

在 lab-aio 和 mba 核对 Apple InstallAssistant.pkg 的 13654790295 字节及 SHA-256 ecc36bf172105f8c3325ceeb4e5ab8cc297260be806eac10b21b784ff40d8173。pkgutil 确认 Apple Software 签名。只在新建 HFS+ 镜像解出安装应用并附上 SharedSupport.dmg，以只读 USB 磁盘提供给来宾。第二次启动使用受限 vmxnet3 网络，QEMU 仅转发 127.0.0.1:49274 到来宾 SSH。控制台确认空白 QEMU HARDDISK 为 68719476736 字节，格式化为 GPT/APFS Herdr。在来宾的 Installer.app/Contents 下执行 `Resources/startosinstall --volume /Volumes/Herdr --agreetolicense --nointeraction`。串口显示 Verifying SharedSupport.dmg。

系统包解压成功，安装器显示 Preparing 100% 和 Restarting。来宾进入 suspended，唤醒后 AHCI 超时循环。暂停后保留 sonoma.raw 和 vars5.fd。从副本启动时 OpenCore 只列出 EFI。检查磁盘发现安装目录中存在 boot.efi，缺少 com.apple.Boot.plist，Preboot 卷中未发现 boot.efi。单独指定安装器路径仍无安装引导项。以上仅是观察结果，根因未定。

禁用来宾 S3/S4 的新盘尝试在恢复环境引导期间按用户要求停止。清理本轮实验副本，保留最初的准备盘。完整 Intel macOS 桌面、普通账号和 SSH 未验收。lab-aio 未运行 macOS。
