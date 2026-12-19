# 2026-12-19 Linux amd64 验证

lab-aio 实际为 hack4fun。使用 a59e1735 加本次未提交源码，在 ~/preview-dev.StHPkR 通过 hako 构建。最终 debug 二进制及 SSH 实验室副本 SHA-256 均为 abf7a74518e0759d8e369cf61e237e13cf83f5c7b9167321638d6bf07e915a50。

- 初版 just test 4426 通过、18 跳过，维护、热路径、集成和文档检查通过。just lint 通过。收紧最终差异长度、补充底部鼠标操作后，最终 cargo fmt --check 及六项相关 nextest 通过。没有重跑全套或 Windows 构建。
- 独立本地 tmux 会话验证 Rust 关键字与中文字符串的 ANSI 颜色、同一文件的两种差异、外部修改自动刷新、撤销后清除。最终版通过鼠标点击底部 Next 和 Prev 在两个修改块之间往返。会话已停止。
- SSH 实验室以临时 probe 验证真实客户端和服务器。首次使用发布配置路径，debug 引导页截获输入。隔离探针改用 .herdr-dev 配置后重建设备，Staged、Changes、未跟踪文件、远端追加后自动刷新和重连通过。记录位于 /opt/herdr-workspace/lab/run-L672YycS/full/probe-20261219-222917 对应的回收目录。临时容器已回收。
- 搜索定位和折行着色、旧端缺少能力时的回退由自动测试覆盖。没有单独实测远程源码色值、重命名或所有终端主题。词法高亮只覆盖常见语法。未替换任何现有安装。
