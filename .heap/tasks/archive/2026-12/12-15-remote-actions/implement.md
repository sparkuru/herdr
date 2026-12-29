1. 复核 Files 路径入队和按键占用，保护路径同名重建测试。将文件读取限制在显式打开动作，绘制只使用已有数据。
2. 增加本地命令筛选、转义、预览、插入和执行确认，覆盖别名、目录隔离、特殊参数与取消。复用 JSON 通道，不改冻结消息。
3. 在 lab-aio 运行 workspace_files、remote_workspace 和 Linux 共享检查。验证旧端、切换目标、重复按键、无自动执行与目标文件差异，记录实测限制。

## 2026-12-15 验收

真实 SSH 在原目标输入中文、空格及单引号参数，预览和实际 echo 参数一致，未自动回车。remote_workspace_command_argument_is_one_quoted_word 与共享运行实例测试覆盖参数及目标隔离。只读客户端用户配置，无项目自动执行、历史、目标配置或新增依赖。缺 files.command.v1 不派发。

复测时仅在 reb1 会话声明命令，同一主机同一目录的 reb2 返回 No actions for this folder。reb1 预览和入队都保留中文及引号，未提交命令。
