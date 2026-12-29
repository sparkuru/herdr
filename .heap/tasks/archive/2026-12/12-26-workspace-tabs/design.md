# Workspace 内部 Search 导航

活动栏只切换容器。页签状态由浏览器持有，复用 SearchLayout。保持插件优先与旧端退化。

兼容约束见父任务原需求 §9。禁止在渲染时进行 I/O，禁止将 SSH Local 槽视为本机。
