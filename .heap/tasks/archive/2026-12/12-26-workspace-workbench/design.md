# 工作台联合交付

复用 12-21-workspace-transfer-continuity 和 12-21-workspace-files-watch，保持独立任务树。跨平台文件句柄先于安全保存，浏览状态独立于队列和文档。新语义用可选 JSON 能力，冻结 generation 1。

兼容约束见父任务原需求 §9。禁止在渲染时进行 I/O，禁止将 SSH Local 槽视为本机。
