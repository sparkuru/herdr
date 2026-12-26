# 跨平台原生传输

保持 PendingFile::create/commit、download_directory 和 read 入口。macOS 固定父目录描述符，独占临时文件并排他发布。Windows 基于目录句柄打开组件、防重解析并以句柄发布。失败关闭能力，不回退路径覆盖。

兼容约束见父任务原需求 §9。禁止在渲染时进行 I/O，禁止将 SSH Local 槽视为本机。
