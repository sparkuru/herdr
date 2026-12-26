# Windows 多行粘贴丢失 LF

## 目标

在 ELYTerminal 等 Windows 宿主中，普通文本和序列化换行报告混合出现时，Herdr Local 和 Remote 的接收端均得到原来的多行内容。修复覆盖任何消费 Paste 的应用，无需修改 Codex、宿主、远端服务或用户全局设置。

## 用户场景与验收

- Windows ELYTerminal Ctrl+Shift+V 向 Herdr 内的 Codex 粘贴 Markdown，标题、空行、列表、代码块、中文和 Emoji 完整保留。对照能记录原始输入的接收端，避免仅凭屏幕折行判断。
- 在客户端 Paste 事件级别精确保留 LF、CR、CRLF、开头和结尾换行、连续空行及其他原始文本。接收端原有平台换行约定不变。
- 保留物理 Enter、Ctrl+J、Ctrl+Enter、Shift+Enter 等按键语义，以及 Windows Terminal、WezTerm、Alacritty 的既有输入路径。保留合法的字面转义文本、未知 CSI、不完整报告及其他不匹配内容。
- 同一段输入无论报告怎样跨缓冲区、拆分批次，都不应出现多发、漏发、提前提交或状态污染下一次粘贴。
- 保持现有 Unix、服务端、SSH、wire、endpoint generation 和默认 Windows 输入模式。禁止全局清洗 ANSI、禁用 Win32 作为正式修复或按目标应用特判。
- 区分可重复的输入层故障和 GUI 间歇触发条件。未取得真实端到端证据的组合标记未验证，不能将合成重放宣称为实机全链路通过。
