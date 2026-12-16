# Herdr Server 跨平台隔离测试实验室

通过真实 SSH 在可重建的被测设备中验证服务能力，保护日常会话。

## 拆分和顺序

1. [定义设备清单、隔离边界和生命周期](../archive/2026-12/12-15-lab-devices/prd.md)
2. [建立 Linux amd64 Docker 基线](../archive/2026-12/12-15-lab-linux/prd.md)
3. [覆盖 ARM64 模拟和 Linux 环境差异](../archive/2026-12/12-15-lab-linux-variants/prd.md)
4. [接入独立 Windows 被测虚拟机](../12-15-lab-windows/prd.md)
5. [接入隔离的 macOS 被测环境](../12-15-lab-macos/prd.md)
6. [自动验收与跨平台能力报告](../archive/2026-12/12-15-lab-matrix/prd.md)

第一阶段为 1、2。3 扩展 Linux，4、5 可独立接入。6 可先汇总 Linux，再补齐平台证据。

## 边界

仅交付测试基础设施。保持 native-uiux 的任务、交互和验收环境独立。与 [安装生命周期](../12-15-herdr-lifecycle/prd.md) 共用测试设备，不在此实现产品安装和卸载。禁止使用开发机默认服务或个人会话充当被测设备。

## 验收

- [x] Linux 基线可独立运行，平台结果区分容器、模拟、原生虚拟机和真机。
- [ ] 按设备记录构建、能力、失败原因和残留，日常服务、配置和数据不变。
