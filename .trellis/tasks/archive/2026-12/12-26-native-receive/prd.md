# 跨平台原生传输

工作方向一：macOS、Windows 原生文件 Transfer

## 4.1 目标

修复 macOS、Windows 上 Herdr 原生远程文件传输能力缺失或行为不一致的问题。

以当前 Linux 实现及既有 Workspace spec 为基线，对齐功能、交互、安全性、错误处理及可靠性。

需要同时考虑：

- Linux 客户端连接 macOS、Windows 服务端。
- macOS、Windows 客户端连接 Linux 服务端。
- macOS、Windows 作为客户端和服务端时各自的文件系统行为。

## 4.2 现有问题线索

重点调查：

```text
src/platform/workspace_files.rs
src/protocol/endpoint.rs
src/protocol/files.rs
src/remote_files.rs
src/remote_files/
src/client/file_connection.rs
src/client/file_connection/transfer.rs
src/client/remote_browser/transfer.rs
src/client/remote_browser/transfer/
src/server/headless/files.rs
src/server/headless/files/transfer.rs
src/server/headless/files/staging.rs
```

此前源码中存在以下线索，务必基于当前版本重新核实：

- `workspace_files::CAN_RECEIVE` 受 Linux 平台条件限制。
- `PendingFile::create`、`commit` 存在 Linux 专用实现。
- 非 Linux 的目录创建、目录定位、文件发布等行为存在差异。
- 历史 Windows 实机验收出现原生下载报 `Outside workspace`、上传能力未提供等情况。
- Windows 路径、盘符及规范化行为需要独立核实。
- 历史 macOS 验收记录不能证明完整的原生双向传输能力。

需要查明实际根因，避免仅移除平台判断、强行声明能力或绕过安全校验。

## 4.3 功能范围

- 单文件上传、下载。
- 多文件批量上传、下载。
- 目录递归传输。
- 保留目录结构及空目录。
- 文件暂存 Stage。
- 拖放及粘贴上传。
- 上传、下载前的 Review。
- 传输队列、进度、取消、重试、历史记录。
- Transfers 面板及其完整交互。
- 中文、Unicode、空格和特殊字符路径。
- 文件权限不足、目标冲突、磁盘空间不足、网络中断等异常。
- 文件传输完成后的目录更新。
- 本地及远程平台差异处理。

## 4.4 安全及协议要求

- 保持根目录及授权边界。
- 防止路径越界、符号链接替换、目录竞态及错误目标写入。
- 正确处理 Windows 盘符、UNC、reparse point、junction、保留名称及平台文件名约束。
- 使用可靠的平台原生文件系统能力实现安全创建与发布。
- 保持普通 Transfer 不覆盖已有目标的语义。
- 完成前不暴露损坏或不完整的最终目标。
- 确保取消和失败后的临时文件清理。
- 保持文件身份、偏移量、大小及回执核验。
- 保留 Stage 的隔离、配额、有效期和清理机制。
- 不重放最终提交结果未知的操作。
- 遵循既有能力协商机制。

重点保护：

```text
files.download.v1
files.download.manifest.v1
files.upload.v1
files.stage.v1
```

平台能力必须以实际可用性为依据。

禁止通过外部 SCP、SFTP、rsync 等绕开 Herdr 原生传输实现来冒充功能完成。这些工具可以用于开发环境准备、部署和独立核验。
