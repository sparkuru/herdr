# 实施与验证
catrice menu40 分工为菜单与停止链路、PORTS 悬停、三语文档、隔离验收与复核。以 .local/menu40-base/src 为输入基线。保护全局菜单、活动栏、兼容协议、普通 detach 和服务隔离。先检查既有行为测试，再补新行为与负面场景。
MA 仅在 lab-aio 隔离环境 Linux x86_64 检查格式、全目标 Clippy、共享模块全量回归、架构、文档及真实终端。仅容器内可执行停止。禁止操作真实服务和安装，禁止提交、推送或归档。

## ports41
复用当前任务，基线 .local/ports41-base/src。catrice 并行 UI 实现与单元测试、独立集成测试、隔离 PTY、三语文档。MA 复核代码、格式及 lint、对应 Linux 回归和真实终端，保护现有会话及安装。

finish43 仅调整 ports/form.rs 和受影响的几何断言。参照 design.md 最后一节，复验定向和隔离 PTY。

ports44 仅改 src/client/shell/ports/form.rs 字段绘制、说明和预览间距，tests.rs 同步原有几何与提示断言。沿用编辑器和命中区域，不动转发、服务和协议。远端定向回归和构建。
