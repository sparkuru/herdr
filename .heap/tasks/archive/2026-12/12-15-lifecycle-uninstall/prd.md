# 本机和 SSH 远端卸载与可选数据清理

[父任务](../12-15-herdr-lifecycle/prd.md) · 阶段 7 · 前置阶段 2、5、6

## 交付范围

提供 herdr uninstall 和 herdr --remote TARGET uninstall。展示主机、用户、程序及数据路径。确认停止服务并移除 Fork 管理的程序、入口、平台包和缓存。独立询问是否删除配置、插件、会话、历史、日志和状态，默认保留数据。

## 验收

- [ ] 保留和清除两条路径均验证。
- [ ] 保护原生安装、迁移源、用户项目、共享目录和其他用户文件。
- [ ] 拒绝、归属不明、符号链接越界、服务未停、Windows 文件占用和 SSH 中断均安全处理，报告残留，重复卸载不触发安装。
- [ ] 保留数据时保留迁移决定。清除时保护共享 ~/.herdr/ 中未归属 Fork 的内容。

## 对照位置

src/cli.rs、src/remote/attach.rs、src/platform/、distribution/install.ps1

## Master 验收记录

OpenCode `ses_d7340ed52ffemLmpy6vv452iCB` 实现，Master 审查并在 lab-aio（hack4fun）的隔离工作区验证。实现提交 `07a70d8d`，变更范围见该提交。

Linux 本机 CLI 测试和隔离 SSH 实测均通过。验证保留数据、重装免问、独立清除授权、目录外和用户项目保护、修改后的插件保留。未登记、多个版本或归属不明时不删除。Windows standalone 未接入此 Unix 清单流程，未验证 Windows 文件占用或卸载时真实 SSH 断线。
