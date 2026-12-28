# Settings 一致性验收

基线 7af52c10 及前序未提交改动。旧预览 SHA-256 6b56f4f75bdb0cd352164f3c1af01e190ce847b6efaa431302717208056e90e4。原始截图显示蓝色选项与箭头互相冲突，Indicators 使用独立两行页脚，右侧空白且缺少关闭按钮。初始文件和运行记录保存在 .local/settings-unify。

仅客户端 Settings 渲染和命中几何。保护五页共用草稿、关闭回滚、错误状态、试听与安装的独立性，保留 Theme 的卡片和键鼠行为。本机 apne3-ops-bastion-04、远端 lab-aio 实际为 hack4fun。两端正式版 v0.9.5-sparkuru-patch-v0.7.0-0070 默认服务运行中。已核对两端样例 repo 的暂存、未暂存、未跟踪项和 plain 非 Git 目录及 README 中的 RemoteDemo。
- 四个 catrice 作业职责见 implement.md。OpenCode 的 pages、frame 和 controls 作业曾中断，检查退出和已有写入后通过原会话恢复，最终均返回 opencode-go/iceman-contributor-free 和默认强度。
- lab-aio 上 just docs-contract-test 和 ui-hot-path-architecture-test 通过（7 + 6 项）。初版编译发现显示宽度和名称借用类型错误。窄屏 Indicators 的预览行覆盖问题由静态审阅发现，补充控件文字和五页关闭位置回归。
- 远端 herdr-build.KaOaDRHa 的 client::shell 与 theme_gallery 597 项通过，Clippy --all-targets --locked -- -D warnings 通过。真实 SSH 独立会话 unify-1527first，148×46 上点 Transparent、Auto 后逐页 Tab，五页右上角 ×、页脚单行和草稿显示正常。Indicators 状态、Sound 试听按钮、Toasts 示例分列，Integrations 状态对齐，无可安装项时没有 Install。点 Integrations 的 × 取消，配置与原件 cmp 一致。未执行安装或实际播放。已关闭该独立会话。
- 最终 herdr-build.alLc924X，修正 Background 行聚焦时的悬停反馈。定向 36 项、fmt、Clippy、config check 和 git diff --check 全部通过。Linux x86_64 预览客户端 0.9.5，SHA-256 b07d52b8b42dab90ec187ecf7785a439fb4fae1e6a728301341525c77dc64554。仅切换 .local/preview/herdr，原构建保留。未改正式安装或重启默认服务。原生 Files、Git、Search、文本高亮和图片缩略图可用，Kitty 未确认。日志见 .local/settings-unify/ready.log。
- 真实 SSH 独立会话 unify-1527end 已关闭。148×46 选 Transparent 后鼠标移回 Solid，ANSI 捕获显示当前值蓝底、悬停浅灰底，焦点指向行名。72×18 查看五页和关闭按钮，Indicators 选项及两行预览互不遮盖，点击 × 放弃草稿，配置逐字节一致。见 .local/settings-unify/endhover.ansi、endtheme、endindicators、endsound、endtoast、endintegrations。未直接复测 ElyTerminal。Trellis 校验通过，architecture.md 超出自动注入长度，可直接阅读。未提交或推送。
