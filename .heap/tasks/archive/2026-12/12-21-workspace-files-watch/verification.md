
## 2026-12-26 Linux 隔离模块验证

hack4fun，herdr-build.3Yt4d2GK，导航快照加阅读器、Stage、平台监听及保存模块。测试编译曾收到 SIGKILL，关闭增量和调试符号后 nextest 18a98d91-f4df-45c6-b094-7ff8155c0b6f，workspace_files、file_preview、highlight、preview_ 过滤共 97/97 通过。此处未接入完整 UI 与联网协议。

## 集成
参见 [SSH 交互](../archive/2026-12/12-26-workspace-workbench/verification.md#ssh-交互) 的实际设备、构建、终端帧及用例记录。Linux 4de8345a 验收通过，后续改动另记。

## 1226 联合更新第 4 步
用户已明确授权。herdr-workspace-integration-1226-copy 第一轮仅后台与测试，第二轮在 C/D 交出共享文件后接线。内部批次上限 128 个普通文件，外部拖入沿用 16 项上限。两种操作都需要明确确认，保留源文件和已完成项，跨 Workspace 不扩展。probe 第三轮增加隔离菜单和拖入场景。
Y1qIW7dr 联合候选 hack4fun run-6Z5kARIO 的 local copy-menu、copy-drop 通过。真实 Herdr TUI 在一次性 tmux 内接收鼠标和括号粘贴事件，验证多选 Copy/Paste、取消、同名拒绝、中文空格、刷新、打开副本和普通终端粘贴。未操作桌面文件管理器或用户剪贴板。

g6LfpM0V 的 Windows 原生测试在独立差分盘 herdr-win01 复现两处失败。先规范化路径丢失 ..，以及已经被 Windows 文件共享锁阻止的替换返回系统错误 32。copy 第 3 轮改为先拒绝原始父路径。测试分别验证允许改名时身份拒绝、锁定时文件未改变及释放后可改名。

a1GsJTyF 在 run-FNVGnF69 的 copy-menu 和 copy-drop 均通过。菜单批量和拖入单个均使用真实 Files 界面，未操作用户桌面。联合证据见 [交付报告](../12-21-remote-terminal-image-preview/report.md)。

XPVwWgcO 的 Windows 真实运行 142 项通过，3699 项过滤，含 workspace_local_copy 10 项。此前拒绝原始父路径和共享锁用例均通过。覆盖菜单批量、选择和目录变更、拒绝同名、取消保留已完成项及没有监听时的主动刷新。
