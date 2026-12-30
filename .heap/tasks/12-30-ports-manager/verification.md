# ports38 验收 · 2026-12-30

用户确认最终规划后启动。catrice 按当时默认 Codex gpt-6.1-terra max 执行。MA 复核各作业并结束账本。ports38-manager 管理器与规则存储，transport 单例及私有 IPC，forward CLI 与转发，ui 列表和操作，layout 几何及输入，panel 底栏，docs 三语，lab 真实 SSH，lifetime Linux 子进程，check 跨层审查，continuity 在线交接。未提交、归档、推送、安装或变更个人服务。

## 远端证据
lab-aio / hack4fun，Linux x86_64，hako remote，9g，默认 nextest 并发，dev/test debug=0。构建和测试日志在本机 .local/ports38-*.log，13 个本轮 /tmp/agent.* 源码快照均已确认清理。临时 SSH 只在断网一次性容器中运行。
- compile 和 tests1 中旧弹层断言及借用错误修复后 tests2 174/174。lint1、lint2、fmt1 的测试条件编译和风格问题均修复。maintenance 维护及集成资产通过。compact 侧栏 15/15，Linux 子进程 2/2，固定尺寸 Ctrl-hover 激活 1/15 窗格调试中位 1206/1182 微秒，navigator 调试 profile 通过。每帧只按侧栏规则绘制，无新增逐窗格循环，未跑完整 release 性能基准。
- suite 快照在详情弹层分支未接完时编译失败。suite2 集成快照 Linux nextest 5186/5186，23 跳过。后续变更聚焦主机计数及选中详情、临时项和 SSH 上下文。final1 最终格式、全目标 Clippy -D warnings、定向 79/79、架构 6/6、文档 7/7、Linux 调试构建通过。最终源码未重跑全套。
- ssh1/2 暴露不可列举祖先的权限问题，ssh3 对照暴露管理器退出残留 SSH，修复为受保护的逐级路径打开和 Linux 父线程退出保护。ssh4 的无复用 bind 误判 TIME_WAIT。ssh5 与 ssh-final 通过，原始 0711 祖先，实查 /proc/net/tcp 无 LISTEN，同端口重启并收发真实 SSH 数据。覆盖不同身份和 Session 的 CLI、冲突、失败脱敏、异常退出、转常驻、全部客户端退出、停止、删除、冷恢复及身份重输。live-final 命名服务 PID 175→198 后停止，管理器 154、SSH 167、原 TCP 流不变且可继续读写。
- 设计细化为侧栏开启时后台约一秒获取快照，动作立即返回快照，未采用推送订阅。每管理器最多 256 规则、32 监听，每监听 8 活动 SSH，CLI 单次 16。规则仅记录 agent 上下文曾提供的标志，不知道实际认证所用密钥。临时项先 Keep 才能编辑。管理器重启后不会自行重建监听。

## 预览
基线 16ca5b84 加工作树，按 hako 纳入的 src 文件排序计算 SHA256 清单摘要 49d74f117636c506e9de09d2754760b12d73dda6d86df66bcb0217224c10150e。远端和本地核对一致，二进制 688debca529b9478d2c61d7b5259120dd4ace2ad3aaaeefc7e8788d7b86a0a8c。已原子更新 .local/preview/herdr，保留旧构建。
本机 apne3-ops-bastion-04 独立预览 0.9.5 默认服务运行，可用 preflight 和 mixed PTY。当前工作窗格继承的 socket 指向正式 0071。远端 hack4fun 默认服务与安装均 0071，无这两项新能力。两端协议 22、generation 1，Files、文本、高亮、Git、搜索、彩色缩略图可用，Kitty 未确认。两端 repo 及 plain 已核对。未实际系统重启、替换安装、做跨平台验证或人工操作桌面，视觉及真实多窗口交互待用户体验。

## ports39 · P8–P10 截图修正

- catrice 默认 Codex gpt-6.1-terra max。ui 负责侧栏、焦点、确认与回归，store 负责权限与原子提交，docs 负责三语草稿，fixture 负责 SSH 环境，pty 负责原生终端交互，check 独立只读审查。MA 核对差异、远端构建、回归及交付。与 ports38 比较基线为 .local/ports39-base/src。
- 修复本人 0775 run 被拒和重复分隔。私有 0700/0600 和路径身份校验保留，renameat 后按已提交处理。新增 Local 留空跟随，编辑保留保存的本地端口，清空后跟随。提交期间防止切换主机，确认取消回到草稿，缩窄时保留可见输入区。
- lab-aio Linux amd64，.local/ports39-*.log。baseline 旧构建首次 CLI 退出，ssh-final 在 0711 祖先、0775 父目录验证真实 SSH 收发、冲突、身份隔离、关闭客户端、崩溃恢复、同端口重启和清理。pty-base/1/2 起初无法创建空间，PTY 容器改为可读祖先，pty3 完成交互但进程识别清理失败。pty-final 采用私有 socket 校验后删除唯一测试规则，140×36 真 Shell 已验证、单分隔、三种入口、输入校验、自动跟随、本地监听、重开和释放均通过。未改用户权限或真实服务。
- suite1 全量 5216 项中 5215 通过、1 失败、另跳过 23。compact_ports_owns_mouse_and_restores_it_after_modal_dismissal 原空白点击落在新增入口，改为独立空白位置，保留弹层与命中断言，另测可点击入口。final1 覆盖失败项的 shell/manager/store 回归 852/852，fmt、架构 6/6、Clippy 全目标 -D warnings 和构建通过。lint1 文档 7/7。未再跑全量。已核对四份远端临时快照不存在。
- 构建 16ca5b84 加未提交工作树，src 摘要 2ae0deaf93505507b37f4e7553483c562b621b2c7679c54d3bb1fffc78c9613b，原子切换独立预览 SHA256 1b4b6e6d294ecef80b343dd2970acd71cc7fd2108f5ea29b9ab7065466df57ca。本机 apne3-ops-bastion-04 预览和预览服务 0.9.5，安装 0071。hack4fun 安装和默认服务 0071。均运行，能力同上轮，repo 与 plain 已核对。用户视觉体验待验收，未替换安装或重启服务。
