# Settings 圆角分组验收

基线为 7af52c10 和工作区前序改动。原预览 SHA-256 b07d52b8b42dab90ec187ecf7785a439fb4fae1e6a728301341525c77dc64554。初始文件与验收记录留在 .local/settings-groups。沿用主界面圆角、文件预览内嵌标题和既有主题颜色。改动限 Settings 显示、内容区和点击位置，不扩展普通窗格渲染，不改变 Agent 检测、状态或配置。保护 settings_overlay、theme_gallery 和跨页草稿回归。

本机 apne3-ops-bastion-04 和开发机 lab-aio（hack4fun）均运行正式版 v0.9.5-sparkuru-patch-v0.7.0-0070。已读两端 repo 状态，均包含暂存、未暂存与未跟踪文件，plain 为非 Git 目录，样例 README 包含 RemoteDemo。

- catrice 四个 OpenCode 作业采用 opencode-go/iceman-contributor-free 默认强度，分别处理框架与 Integrations、Theme、其他页面、跨页回归。复核修正加载态、计数、单行窗口卡片优先、标题借用和三个显式计数循环。四路均通过审阅。
- lab-aio 的 herdr-build.cVZTzz5t 通过 fmt、client::shell 和 theme_gallery 共 599 项、Clippy --all-targets --locked -- -D warnings。未跑无关全套。Linux x86_64 调试预览 0.9.5，SHA-256 5ed08614484ccf1965fa4a7d3ac255a1bcc49d88d105d40430fa0cd1bd1b2b96，核对远端与取回文件相同，config check 和 git diff --check 通过。只切换 .local/preview/herdr 软链接，保留旧构建。日志见 .local/settings-groups/build.log。
- 真实 SSH 使用单独的 groups-1550end 会话和测试配置。148×46 点 Dark 下边框没有出现草稿，滚至 Light · 7 和 System，点击 Terminal 触发预览，滚回 Dark · 10。Tab 依次检查其他四页和未保存状态。点 × 后配置与原件逐字节相同。72×18 检查五页控件、关闭和 Esc，配置未变。已关闭独立会话，未执行安装、播放或写入正式配置。未直接在用户终端模拟器复测。
- 本机预览所连 herdr-dev 0.9.5 运行中，远端默认 0070 运行中且兼容。Files、Git、Search、纯文本、高亮、彩色缩略图可用，Kitty 未确认。未替换正式安装或重启默认服务。验收步骤在 .local/settings-groups/manual.md。
- Trellis 校验通过，architecture.md 超出自动注入长度。未提交或推送。
