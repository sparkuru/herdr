15:00 录屏确认精修。保留布局和现有交互。当前选项用强调底，焦点单独标识，hover 不改变草稿。透明预览保持真实透明并保护对比度，Terminal 卡片在浅色背景可读。右侧细滚动条只在溢出时出现，标示滚动位置，不覆盖命中。保留窄屏、选中卡片色样和显式用户配置。仅客户端 Settings 视图，不改共享模块、输入协议或安装。MA 通过 lab-aio 定向回归和真实 SSH 验收。
catrice theme-polish-controls 独占 settings_cards.rs，theme-polish-mini 独占 theme_mini.rs，theme-polish-scroll 独占 theme_gallery.rs（滚动条绘制函数由 controls 调用）。
