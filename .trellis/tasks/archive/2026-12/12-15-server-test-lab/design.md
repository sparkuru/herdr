# 设备隔离与证据

仓库只保存可复用定义、样例生成逻辑及运行说明。lab-aio 将实验数据置于 /opt/herdr-workspace/lab/，按运行和设备分开保存实例、样例、产物与报告。Mac 和 Windows 设备使用各自隔离磁盘。禁止把宿主 HOME、日常配置、SSH 私钥或 Docker 控制套接字挂进设备。

客户端通过独立 SSH 别名走真实连接。先核对设备身份，再执行只读 status 和连接，区分目标程序与运行中服务。记录 OS、架构、后端及版本来源。测试失败保留诊断，重置只针对本次清单。已有 hako 负责构建，被测端独立运行。参考 src/remote/attach.rs、src/remote_files.rs 和 docs/next/website/src/content/docs/persistence-remote.mdx。
