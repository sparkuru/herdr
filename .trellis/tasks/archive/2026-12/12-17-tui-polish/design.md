# 设计草案

preview.html、preview.png 和 agents.gif 演示视觉节奏。网页使用模拟主题、样例数据及简化排序，原生端使用现有 palette 和终端列宽，不依赖浏览器、图片协议或 SVG。

- src/client/shell/sidebar.rs 与 agent_sidebar.rs 按可用宽度居中标题。普通视图整行标题为固定排序热区，悬停提示不挤动标题，切换后仅更新悬停文字。窄栏避免覆盖。activity.rs 中仅缩小启动器背景绘制范围，保留按钮矩形和提醒。自定义视图优先。tabs.rs、activity.rs 与 composition.rs 共用现有布局与命中矩形。
- agent_sidebar.rs 复用 indicator_status，Working 有待答问题时优先提示，保持实际状态与排序。保留 Blocked 和 Unknown 的原有语义。可用第二行尾部至少五格时显示错峰波形，空间不足仅用左侧符号。Done 仅在观测到完成转换时短暂收束，首次载入及滚动不重播。Ask 保持问号，外围间歇变化。Hover 用主题层次，不移动文字。
- 按端点和 pane 身份生成稳定相位，共用客户端时钟，仅可见动态行需要刷新。网页响应 prefers-reduced-motion，原生提供减少动态选项。低动效仍保留不同形状。
- remote_browser/search.rs 将模式控件从标题移到输入框下，用 SearchLayout 统一绘制和命中。清空时丢弃过期结果。高度不足时优先保留输入框、模式与反馈，沿用紧凑布局。remote_browser.rs 预留状态和计数列，按终端宽度截断。file_preview.rs 保持关闭交互和截断警告。

本轮以用户 11.45.16 录屏和截图为准，替代原五格限制。仅对可见双行 Agent 绘制。使用主题色混合和字符点阵近似背景图形。终端无法叠加文字与透明矢量图层。保留局部刷新、遮挡检查和原身份边界。

在客户端按现有完成序号和已查看投影绘制。状态排序、通知、协议不变。使用原有波形、主题混色和局部刷新。

原生 WORKSPACE 复用 sidebar_bg 和现有 Tools 探测结果，保留主题可读性、菜单和本地插件边界。
