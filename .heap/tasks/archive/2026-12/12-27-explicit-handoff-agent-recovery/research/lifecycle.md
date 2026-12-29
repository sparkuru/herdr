# 生命周期依据
- src/server/headless/lifecycle.rs 正常退出会清理托管记录。src/server/headless/reattach.rs 校验面板映射与所有权。不可复用普通 stop 充当交接。
- src/platform/pty_supervisor/control.rs 的窗口是 1 MiB，src/platform/pty_supervisor.rs 满窗停止读取。仅在明确进入等待状态时允许丢弃历史，不能放宽身份检查或重放输入。
- src/remote/attach.rs 生成旧版 live-handoff 调用。src/cli/completion.rs 已有隐藏断言。
- [ConPTY 关闭](https://learn.microsoft.com/en-us/windows/console/closepseudoconsole) 会通知客户端退出。[Job Objects](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects) 可能在最后句柄关闭时终止子进程。需要实测启动者退出、文件占用以及宿主清理。
- [Windows 会话结束通知](https://learn.microsoft.com/en-us/windows/win32/shutdown/wm-queryendsession) 需要区分询问、取消和实际结束。日常持久化应能独立于关机通知工作。
- [VS Code 终端会话](https://code.visualstudio.com/docs/terminal/advanced) 区分原进程重连和重建。Herdr 的冷恢复另依赖 Agent 自己的持久记录。
- architecture.md 超出注入长度，实施和检查前直接阅读完整文件，尤其是 Supervised Linux terminals。
