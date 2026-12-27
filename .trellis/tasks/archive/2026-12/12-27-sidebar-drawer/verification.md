# 桌面侧栏抽屉验收

基线 d48e3871。用户批准整份审阅稿后创建任务。Catrice 通过 Codex CLI 调度 gpt-6.3-astra medium。drawer27-ui 第 3 轮完成客户端与行为测试，drawer27-lab 第 2 轮完成探针及中英日文草稿，drawer27-review 第 1 轮独立审查。审查涉及中间态的拖放冲突、刷新失败、短窗恢复和最小宽度。远端初测还发现列表视口高度为零时焦点定位请求提前消费，修复保留原有两项焦点断言。

## 原生交互

lab-aio（hack4fun）Linux x86_64，Hako 工作区 /opt/herdr-workspace/lifecycle.XZwhzYx5/herdr-build.JJKYIhRX。远端格式化后逐文件比对 Rust 源码和探针，确认一致。隔离终端使用 scripts/server-lab/organization.py，运行记录存于 /opt/hd.AWEUSb，19/19 通过，隔离服务均已停止。候选和本地预览文件 SHA-256 均为 25dbec5a310bb81f81764cd4a3824165e5e3bb67d63facbf3b2241262b26aedb。

- baseline、fold、divider、compact 验证主标题常开、悬停计数、排序、短窗、窄侧栏、调高和复位。短窗两标题共用一行。侧栏最窄时优先保留按钮。
- hide-space、hide-agent 及各自的 -drag、-double，另有 hide-second、cancel，验证菜单、框内滚动、偏好写入、二次投放、取消与恢复。hide-second 最终帧中隐藏框左右各缩进两格，18 到 21 行显示标题、两项和底边。第 22 行留空，第 23 行为固定 +，第 24 行为分隔线。
- menus、tab、agent、pane、background、background-drag、background-first 验证拖放与菜单、焦点和终端身份、进程和 cwd。空后台收起时不占行，主动打开显示提示。fold 中展开显示 ▾ background (1)，折叠显示 ▸ background (1)，刷新仍折叠，挂回后消失。

## 使用边界

本地 apne3-ops-bastion-04 预览 0.9.5。原生 --remote lab-aio status 确认远端默认服务运行中，v0.9.5-sparkuru-patch-v0.6.0-0060，协议 22、端点代际 1 兼容。远端原生 Files、Git、搜索、文本、高亮、彩色缩略图可用，Kitty 未确认。这些能力独立于本地插件。已检查两端 repo 的已暂存、未暂存、未跟踪样例与非 Git plain。未修改正式安装、用户会话或样例内容。未在用户实际桌面、浅色主题或 Windows 客户端进行人工验收。

## 验证记录

- 在性能编译并发期间，首轮全量检查有两项 live_handoff 修饰键输入用例收到普通回车。保持代码、断言不变，两项单独执行均通过，客户端 547 项通过。基准结束后完整重跑 Nextest 4750 项通过、21 项跳过。未确定首次失败原因。
- just bench-render-scale 在默认文件系统上通过 7/8。唯一失败项要求 CoW 源保留。同一优化测试二进制在独立临时 Btrfs 挂载下通过 native_file_render_scale_profile，开启源保留时 1 到 15 窗格为 911 → 1017 µs。
- 120×40 客户端合成中位数，1 到 15 个后台工作区为 406 → 420 µs（+3.4%），1 到 15 个活动窗格为 449 → 450 µs（+0.2%）。前次记录分别为 414 → 423 µs、476 → 472 µs。共享主机单次测量仅用于观察趋势。
- 交付提交 25a2e6de。just check 的 CI 阶段通过，随后 Windows 阶段因新工作区缺少 SDK 链接停止。恢复指向已有 /app/target/windows-cross 的链接，原样补跑剩余 just windows-lint 和 just docs-contract-test 均通过，文档检查 7/7。
