# 跨平台生命周期验收与使用文档

[父任务](../12-15-herdr-lifecycle/prd.md) · 阶段 8 · 前置阶段 1 至 7

## 交付范围

整理路径表、授权提示、迁移恢复、离线部署、停止与卸载示例。更新 docs/next 和 Fork 构建指南，记录实际覆盖的平台、版本和未验证项。

## 验收

- [ ] 隔离样例串联普通版与 Full、原生迁移、旧服务复用、首次上传、断线重试、全部停止、保留数据重装和清除。
- [ ] 核对两端前后文件清单及源摘要，真实用户服务与数据不受影响。
- [ ] 本机及 SSH 分别验证未设置 HERDR_HOME 的新安装落在登录用户 ~/.herdr/，拒绝迁移后重启免问。

## 对照位置

docs/next/website/src/content/docs/persistence-remote.mdx、docs/fork-release.md

## Master 验收记录

OpenCode `ses_d73408189ffeyvUNphYCmBpQ18` 实现，Master 审查并在 lab-aio（hack4fun）的隔离工作区验证。实现提交 `71fc8bf7`，变更范围见该提交。

最终 Linux x86_64 构建及双用户 SSH 通过，见父任务 verification.md。旧设备登录和重连均保留原摘要。阶段 03、04 以合成包验证 Full。Windows、macOS、跨架构实机、真实发布与真实用户的破坏性操作不在本轮实测范围。
