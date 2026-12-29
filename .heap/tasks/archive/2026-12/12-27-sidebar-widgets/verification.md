# 桌面侧栏验收

2026-12-27，基线 a3d591e9，交付 c1c8ab96。Catrice 使用 gpt-6.3-astra medium，widget27-ui 第 2 轮、widget27-lab 第 4 轮、widget27-review 第 1 轮均已验收。范围仅桌面展示与输入，保留运行环境、协议和现有服务。

## 交互

lab-aio（hack4fun）隔离终端使用 scripts/server-lab/organization.py 和真实鼠标事件。19/19 通过，测试服务全部停止。

baseline fold divider hide-space hide-agent hide-space-drag hide-agent-drag hide-space-double hide-agent-double background-first cancel compact menus tab agent pane background background-drag hide-second

- R1 常态只显示居中的 spaces 和 agents。核对标题与留白、悬停和折叠时的数量、分隔线和紧凑窗口。
- R2 hide-second 最终画面第 20 行为 hidden (2)，第 21、22 行各一个无分支工作区，固定 + 在第 23 行，分隔线与 agents 在第 24、25 行。覆盖拖动、菜单、取消、恢复及混合行高滚动。
- R3 空后台折叠时仅一行。点开显示 Drag an agent here 和 Right-click a pane。检查刷新、拖动调高、双击复位、收起、首次入池自动展开和挂回工作区。

## 远端检查

Linux x86_64 Hako 隔离目录 /opt/herdr-workspace/lifecycle.XZwhzYx5/herdr-build.Xv7ZKr6W。格式、Clippy 和 just check 通过。Nextest 4744 通过，21 跳过。包含维护检查与 Windows 交叉 lint，未运行 Windows 客户端。

just bench-render-scale 首次 7/8，默认文件系统不能保留 CoW 源文件。同一优化测试程序在临时独立 Btrfs 挂载下单跑 native_file_render_scale_profile 通过，源保留开启时 1 到 15 窗格中位数 1010 → 1124 µs。固定 120×40 的客户端合成中位数，后台工作区 414 → 423 µs（+2%），活动窗格 476 → 472 µs（−1%）。共享主机单次测量仅用于观察扩展趋势。

## 预览

本地 apne3-ops-bastion-04 的 .local/preview/herdr 为上述 19 组场景使用的 0.9.5，SHA-256 为 e1ba7d337c284d0d1d23eec4639bae2f2a92a35078216ad71223b3365cd6d3fe。默认会话运行中。原生 --remote lab-aio status 确认远端默认服务 v0.9.5-sparkuru-patch-v0.6.0-0060 运行中，协议 22、端点代际 1 兼容。远端原生 Files、Git、搜索、文本、高亮、彩色缩略图可用，Kitty 未确认。这些能力独立于本地插件。两端 repo 和 plain 样例保留。未替换正式安装，未在用户活动会话中执行交互测试。
