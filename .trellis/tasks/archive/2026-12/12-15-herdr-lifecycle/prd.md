# Herdr 安装与远程部署生命周期

让同一套 Herdr 程序既能按需下载，也能通过 Full 包离线部署。用户只需选择 SSH 目标，已有兼容服务直接连接。安装、复制数据、获取资源、替换程序和清除数据分别说明影响并征得相应授权。

## 当前基线

0040 及当前工作区中，src/config/io.rs:30 分别解析配置与状态。src/session.rs:166 将命名会话置于配置目录。distribution/install.ps1:604 已使用 HERDR_HOME。src/remote/attach.rs:1611 查找兼容程序，:2239 选择安装来源。现有 Fork 禁止下载上游应用。参照[远端最小安装评估](../12-15-remote-minimal-footprint/prd.md)，本计划保留完整远端 Server。

## 交付及验收

每项链接列出具体场景，编号表示依赖关系。全部子项通过后汇总两端文件变更和验证证据。

| 编号 | 子任务 | 前置编号 |
| --- | --- | --- |
| 1 | [统一 HERDR_HOME 与安装归属](../12-15-lifecycle-home/prd.md) | 无 |
| 2 | [首次启动检测与只复制迁移](../12-15-lifecycle-migration/prd.md) | 1 |
| 3 | [普通版与 Full 全平台资源包](../12-15-lifecycle-full/prd.md) | 无 |
| 4 | [授权获取、校验和缓存目标平台包](../12-15-lifecycle-packages/prd.md) | 1、3 |
| 5 | [SSH 兼容复用与按需部署](../12-15-lifecycle-deploy/prd.md) | 2、4 |
| 6 | [本地及远端停止全部会话](../12-15-lifecycle-stop/prd.md) | 1 |
| 7 | [本机和 SSH 远端卸载与可选数据清理](../12-15-lifecycle-uninstall/prd.md) | 2、5、6 |
| 8 | [跨平台生命周期验收与使用文档](../12-15-lifecycle-acceptance/prd.md) | 1 至 7 |

## 共同约束

- SSH 端只使用目标登录用户自己的路径和授权。本机环境不直接转发为远端路径。
- 保留稳定端点兼容、单会话行为、既有独立集成与 Agent 清单更新。应用自更新仍关闭。
- 不发布版本、不替换现有安装、不对真实用户数据执行破坏性验收。纯 SSH 免安装模式另议。

## 已确认的目录和迁移规则

1. 显式 HERDR_HOME 优先。未设置时，新 Fork 默认使用当前用户的 ~/.herdr/，Windows 对应 %USERPROFILE%\.herdr。能明确识别的旧 Fork 继续兼容原路径。
2. 首次发现原生数据时询问是否复制。接受只复制，拒绝使用独立空数据目录。两种决定均写入专用检查文件，后续免问。非交互和迁移失败不算拒绝。
3. SSH 以目标登录用户为准。原生安装、迁移来源和其他用户的数据始终排除在卸载范围之外。

[设计与恢复策略](design.md) · [实施及验证顺序](implement.md)

[实测结果和覆盖限制](verification.md)
