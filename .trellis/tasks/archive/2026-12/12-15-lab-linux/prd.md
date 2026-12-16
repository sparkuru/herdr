# 建立 Linux amd64 Docker 基线

在 lab-aio 按需创建完整、未安装、精简和旧版 Server 设备。

[Herdr Server 跨平台隔离测试实验室](../../../12-15-server-test-lab/prd.md) · 子任务 2

前置依赖为 [定义设备清单、隔离边界和生命周期](../12-15-lab-devices/prd.md)。遵守父任务隔离规则。

## 验收

- [x] 通过真实 SSH 和 Herdr 原生 CLI 验证首次部署、兼容复用和只读 status，未运行时报告能力未知。
- [x] 完整设备检查 Files、Git、搜索、预览、传输及重连。分别移除 Git、rg，核对降级和终端可用性。
- [x] 记录旧版来源及哈希，验证缺失能力仅影响对应动作。重置后重跑并对比文件清单。
