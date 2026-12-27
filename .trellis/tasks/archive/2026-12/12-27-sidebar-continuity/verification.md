# 侧栏组件与追加入口验收

基线 0673b40c。已获用户批准，实施中另确认 R4 取代此前固定在分区底部的 +。Catrice 使用 Codex CLI gpt-6.3-astra medium，frame27-ui 第 2 轮完成 Rust 实现与测试，frame27-plus 第 2 轮调整单端、多端新增行，frame27-lab 第 3 轮对齐探针和英中日文档，frame27-review 第 1 轮独立审查。修复满屏按钮落入 Hidden 下方、无活动栏的命中宽度、短窗恢复、极矮框收起位置和空池提示截断。

## 远端交互

Hako 在 lab-aio（hack4fun）的 /opt/herdr-workspace/lifecycle.XZwhzYx5/herdr-build.GNI4pVDC 编译 Linux x86_64。核对格式化后的 Rust 源码。scripts/server-lab/organization.py 在 /opt/hf.hsaaVu 独立终端进行 19 组验收。全部通过，测试服务均已停止。二进制 SHA-256 为 44812a4fd20807091dd24b264f4198e7a111ac2895626e03e256b938d0b337cc。

- baseline、fold、divider、compact。主区常开，悬停文字 grouped → priority → grouped。右键 agents 打开空池，拖动及双击顶边，刷新和收起。13 列侧栏缩写 bg，空态提示完整分三行。9 行窗口保留操作。标准布局隐藏与后台都向内缩一格，展开和折叠保持同列。
- hide-space、hide-agent、两者的 -drag 和 -double、hide-second、cancel。145×45 窗口中，可见工作区由两个减到零，+ 依次位于第 6、5、4 行。框底维持第 22 行，第 23 行留白，分隔线在第 24 行。覆盖第二次投放、滚动、悬停、取消、恢复。
- menus、tab、agent、pane、background、background-drag、background-first。原有右键入口、附加与移动行为可用。检查进程身份、TTY、cwd 和归属。无后台任务时不常驻。空间不足以同时绘制完整边框、动作和名称时，三行框优先显示动作。
- 动画由客户端按 20 ms × 6 步调度。终端探针确认过渡后布局，Rust 测试覆盖中间帧、反向切换、关闭动画和定时结束。未在用户实际桌面或浅色主题上主观评估动画流畅度。

## 预览边界

本地 apne3-ops-bastion-04 仓库预览 0.9.5。原生 --remote lab-aio status 确认远端默认服务 v0.9.5-sparkuru-patch-v0.6.0-0060 运行中，协议 22、端点代际 1 兼容。远端原生 Files、Git、搜索、文本、高亮和彩色缩略图可用，Kitty 未确认，以上独立于本地插件。已核对两端 repo 已暂存、未暂存、未跟踪文件和非 Git plain。保留正式安装、现有会话和样例。

## 检查结果

- eb90f1b0 的远端 just check 通过，4757 项通过、21 项跳过，包含维护检查、Windows 交叉 lint 和文档契约检查。在中间版本曾观察到窄窗排序未切换，最终候选的原生往返操作和逐格点击回归测试均通过，未能确认此前失败的单一原因。
- just bench-render-scale 默认文件系统通过 7/8，要求写时复制的 native_file_render_scale_profile 使用同一优化二进制在独立 Btrfs 补跑通过，源保留开启时 1 到 15 窗格由 910 到 1009 µs。120×40 下常态客户端合成中位数，后台工作区 415 → 446 µs（+7.5%），活动窗格 446 → 448 µs（+0.4%）。上轮分别为 406 → 420 和 449 → 450 µs。共享主机单次数据用于观察规模变化。
