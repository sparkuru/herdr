# 平台层初版
herdr1226-receive 第一轮期间，在 hack4fun 的 herdr-build.Syppcq1P 将平台模块叠加于 953c60c5，使用已有 SDK 和 dev profile，关闭调试符号和调试断言。两目标编译完成，未使用导入警告。仅版本及隔离会话 status 实测。客户端 0.9.5，wb1226 服务未运行，能力未知。未替换现有安装。
- mba /tmp/herdr1226.ADKiFY39/herdr SHA256 4575079f058b36c419609d44298470f0f5bd710f1124afa77a9bd5443a5cd316
- windev-iidaro %TEMP%\herdr1226-01a2b058\herdr.exe SHA256 3ce4db9181e24f982b378660012b54e3eef9e19f39f5af4a55fc9b218e85d897

哈希与构建端及本机中转一致。此快照早于最终 ACL、下载盘符与 Stage 清理修复，不作为功能验收。第二轮已交回原作业补齐。

## 设备行为测试
- herdr-build.9yLuXMZO 使用基线和导航快照，叠加接收、Stage、watch 与 edit 平台模块。Windows test1.exe 7e96d39cf825fcddc23f78b84feecd9335f82ee49a41bba873b09c41bfa9395b，17/21。四项发布或 Stage 失败，Win32 32。macOS test1 81be55a77fcad6774381285f4aa6d79e14b5d0cc17b366d8691fa78d0f1d2161 在 mba 实测 22/22。
- herdr1226-receive 第三轮保留父目录保护，改为同目录按句柄重命名，禁止外部移动临时文件。herdr-build.M1bGXUhz 的 test2.exe 06f17eb5c16efb16619fb911580046dda3131cd643729969659d5d5764f637eb 在 DESKTOP-PNR0UK6 实测 22/22。两端运行过滤 platform::workspace_files workspace_files_stage --test-threads=1。仅验证本机文件系统，未覆盖后续递归上传。

wb1226-zt7CQJx2 的 e18e32e8 作接收端、953c60c5 作发送端，原生普通传输 4/4。上传权限 w_7ek20n、写入限额 zp8uqvfu，下载 8ur9nhfb、cgtmvo_2。RLIMIT_FSIZE 触发 EFBIG，并未耗尽卷。首次上传输入框光标使首字符滚出，改 Home 后核验完整路径。错误反馈、无错误发布、摘要与清理通过。证据目录 limits/。

[三平台实机](../12-26-workspace-workbench/verification.md#三平台实机) 包含跨平台收发、Stage、保存、冲突、提交回执及隔离服务状态。
