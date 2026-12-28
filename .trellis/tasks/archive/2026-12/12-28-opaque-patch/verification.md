# 实色终端增量颜色回归

基线 7af52c10 叠加前七个未提交任务。旧预览 SHA-256 5ed08614484ccf1965fa4a7d3ac255a1bcc49d88d105d40430fa0cd1bd1b2b96。本机 apne3-ops-bastion-04，SSH 别名 lab-aio 实际 hack4fun。两端安装 v0.9.5-sparkuru-patch-v0.7.0-0070。两端 repo 样例均有暂存、未暂存和未跟踪文件，README 含 RemoteDemo，plain 为非 Git。
- 旧客户端在命名会话 opaque-1628base 中以 148×46、One Light 实底连接 0070。输出混合默认色、ANSI 红字和蓝底，Ctrl+L 清屏，ls -la /tmp/HERDR_PREVIEW_FILES/，再打开并取消 Settings。tmux capture-pane -ep 各帧中 SGR 49 分别出现 5、4、14、0 次。清屏后的空格及新输出落入宿主背景，重绘后恢复。证据在 .local/opaque-patch/base-*。初次 old 会话路径多带一层 repo，已用正确路径重做基线。两会话均已关闭。
- 直接原因是 apply_pane_surface_patch 只克隆原始颜色，完整合成会依据客户端主题替换 Reset。修改发生在客户端可显示补丁的既有复制步骤，每补丁计算一次策略，只触及变更单元，保留服务端原始帧、透明模式和回退路径。没有增加按窗格扫描、全帧遍历或协议字段。
- 两个 Catrice 作业使用 opencode-go/iceman-contributor-free 默认强度。分别复核去除同名转发和重复测试构造。新测试 retained_surface_patch_fast_path_maps_defaults_like_full_composition 同时检查快路径确实生效、缓存保持原始行、补丁与重绘的颜色及光标一致。
- lab-aio 的 herdr-build.hoaVA3SK 预览经真实 SSH 独立会话 light、dark 检查 One Light、Nord 实底。默认色、Ctrl+L 后空格、目录输出均无 SGR 49，显式 ANSI 红字蓝底保留。浅色滚动 120 行，显式 RGB 128/64/32 和连续退格后重绘，捕获完全相等。
- 最终 herdr-build.FY1uiaT8 经 rustfmt 只移除一处空行。Linux x86_64 调试预览 0.9.5，SHA-256 155d918000ab315f91b759bea217af6648142300174632f1ce77d01f3c917247。fmt、601 项客户端及增量相关测试、Clippy --all-targets --locked -- -D warnings、git diff --check 通过。独立会话 transparent 和 final 通过 SSH 验证透明保留宿主默认色，实底无残影。两者 ls 输出在重绘前后均逐字节一致。最终 One Light 增量帧与旧版完整重绘帧也完全相等。所有独立会话已关闭。tmux 捕获验证了客户端输出，未直接在 ElyTerminal 复测。未运行无关全套或发布检查。
- 未扩大按窗格循环。额外比较 herdr-build.GXA5kYaX 和最终快照，运行 bench-render-scale 所含的 server::render_scale_benchmark::render_scale_profile 单项，使用 debug 配置，不是完整 release 基准。客户端完整合成中位数（µs，1/15）后台工作区 1372/1707 → 1449/1780，比例 1.24 → 1.23。活动窗格 1434/1446 → 1529/1533，比例 1.01 → 1.00。单次样本绝对耗时上升约 4–7%，没有额外随窗格数量放大的迹象。此项不直接测增量补丁延时。见 .local/opaque-patch/{before-scale,patch-scale}.log。
- config check 通过，预览入口已切换，旧版本保留。本机 herdr-dev 0.9.5 和远端默认 0070 服务均运行，原生 Files、Git、搜索、文本高亮及图片缩略图可用，Kitty 未确认。未更改正式安装和服务，未提交或推送。两路均通过验收。Trellis 校验通过，architecture.md 超出自动注入长度。
