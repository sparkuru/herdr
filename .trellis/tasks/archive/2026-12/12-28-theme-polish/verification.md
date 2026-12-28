# 主题页精修验收

基线为 7af52c10 和前序工作区改动。预览构建 f42cc73bd02982dfe1d2d33539674f0d3caf763760577e282ed9c435697b340d，原始三文件快照保留于 .local/theme-polish。15:00:01 录屏 00:17 和 00:58 可见透明背景时 Solid 高亮，右侧预览的浅色主题文字落在深色背景上。00:29 在浅色面板上 Terminal 名称难读，列表到末尾缺乏提示。

范围限客户端主题浮窗的显示和命中几何，未扩展每窗格渲染或常驻热路径。沿用现有主题背景、预览、选择、关闭、滚动和尺寸回归，配合真实 SSH 的 ANSI 颜色与截图核查。
- apne3-ops-bastion-04 本地预览通过原生 SSH 到 lab-aio（hack4fun），不更改安装、用户配置或默认会话。旧版 polish-150001old 和首轮 polish-150001new 使用独立配置及 tmux，固定 One Light。通过鼠标输入点选 Transparent，148×46 比较 oldtrans.ansi 和 newtrans.ansi，强调色 RGB(64,120,242) 从 Solid 转到 Transparent。焦点独立使用 ▸。透明预览在宿主外观未知时使用默认前景和背景。oldbottom.ansi 中 Terminal 前景为终端默认，newbottom.ansi 为 RGB(56,58,66)，面板为 RGB(250,250,250)。72×18 下检查滚动和退出，Esc 后配置 cmp 一致。两个测试会话均已停止。
- 首轮 36 项定向测试全通过，Clippy 拒绝两处同类型转换。去掉冗余转换，滑块改用粗竖线以区分相邻卡片边缘。三项派工均由 catrice 管理，OpenCode 使用 opencode-go/iceman-contributor-free 默认强度。
- 最终 Linux x86_64 构建 herdr-build.MDOu6Eci，cargo fmt --check、36 项定向 Nextest、Clippy --all-targets --locked -- -D warnings、config check 和 git diff --check 通过。范围仅设置页，未跑全量。见 .local/theme-polish/finish.log、finish.formatted。客户端 0.9.5，SHA-256 6b56f4f75bdb0cd352164f3c1af01e190ce847b6efaa431302717208056e90e4。最终真实 SSH 会话 polish-150001end 在 148×46 和 72×18 验证粗滑块首尾可达、末卡点击和 Esc 退出不写配置。记录 endwide、endbottom、endclick，已停止该会话。未在 ElyTerminal 直接复测。
- 只更新 .local/preview/herdr 并保留原构建。两端正式版 0070 服务正常，本机开发服务 0.9.5 运行中。两端 repo 和 plain 已核对，样例步骤见 .local/theme-polish/manual.md。未改安装、提交或推送。上下文校验通过，architecture.md 超出自动注入大小限制，可在仓库直接阅读。
