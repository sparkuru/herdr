# 核对步骤

1. 对照归档的远程浏览验收和当前 remote_status、SshStdioBridge 及 Files Context 实现，确认现有失败与恢复约定。
2. 区分交互 shell、仅文件子系统和两者均允许的主机。核对每种情况的依赖、文件写入、重连和维护成本。
3. 记录采用条件、需要用户决定的范围和回退路径。检查链接和变更范围，保持产品代码无变化。

已静态核对 src/remote/attach.rs 的 remote_status、prepare_remote_herdr 和 SshStdioBridge::start，以及 src/server/headless/files.rs 的 Roots 和 Fetch。结论见 design.md。未实现入口，未向受限主机发起连接，研究新增远端依赖及文件均为零。表中为可行性判断，未实测受限主机。

## 2026-12-15 验收

建议搁置。已复核 shell、SFTP、会话身份和重连成本。见 design.md。没有实现新入口、安装程序或改变连接失败行为。
