# 设备与隔离

按 [Apple 的虚拟化说明](https://developer.apple.com/documentation/virtualization/running-macos-in-a-virtual-machine-on-apple-silicon) 在 mba 选取兼容恢复镜像。使用独立私有目录，初始 2 vCPU、4 GiB，串行运行。先核算镜像、安装和还原副本峰值空间。关闭共享目录，限定实验 SSH 路径。关机后克隆完整 VM 包，包含磁盘、机器标识、硬件模型、辅助存储。相同标识的实例不并发启动。

Intel 优先核对可用镜像和引导支持，在 mba 评估 [QEMU TCG](https://www.qemu.org/docs/master/about/emulation.html) 整机模拟。支持指令模拟不保证 macOS 能引导。按 [Sonoma 许可第 2 节](https://images.apple.com/legal/sla/docs/macOSSonoma.pdf#page=2) 采用 Apple 品牌宿主。lab-aio 用于脚本验证与客户端，不承载 macOS 来宾。

沿用现有矩阵状态语义，独立追加新证据，保留历史报告。仅记录脱敏结果。停止时只回收本轮进程、转发和工作副本，保留可还原基线与诊断。
