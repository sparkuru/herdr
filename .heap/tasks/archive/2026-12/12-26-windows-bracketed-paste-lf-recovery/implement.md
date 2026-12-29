# 实施顺序与验收

- [ ] MA 核对 Git、已有工作、任务上下文和 Catrice 状态。阅读设计及当前输入路径，按 Trellis 流程 start 本任务。执行单限定 Windows 输入层及同模块测试，MA 负责远程命令及独立检查。
- [ ] 先经真实 mapper + pump / translate 路径复现混合正文失败，覆盖原始 VT 标记和 Win32 编码标记差异。记录修复前后期望与实得，避免只有 helper 测试。
- [ ] 实施方案 A。验证 CR 对、LF 四报告、混合 CRLF、连续空行、首尾、中文 Emoji Markdown、长文本及已有全报告 UTF-16/代理对路径。按字节比对正文、事件类型和事件数。
- [ ] 负例覆盖缺项、乱序、错字段、重复、插入字符、未知 CSI、普通可见转义文本、已解码载荷及粘贴外实体按键。对代表性输入逐个切分点、跨批次、idle、连续两次粘贴及未闭合标记做验证。
- [ ] MA 在 lab-aio 执行适用的聚焦检查。先看 justfile 与实际测试名，检查筛选命中数量，复用已有测试，不为简单实现重复加测。

```bash
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just test-one windows_vti
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote just test-one bracketed_paste
HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote cargo fmt --all -- --check
```

- [ ] 复用已配置的 Windows x86_64 MSVC SDK 与 scripts/windows_cross.py，在 lab-aio 构建候选主程序和必要的测试程序，分别核验来源与摘要。不得将测试程序误作主程序。Windows 原生测试参考 scripts/windows_input/README.md。共享模块变化按仓库规定补全套检查。
- [ ] 在 Windows 专用隔离会话验证默认 Win32 路径。对照 ELYTerminal ConPTY、Windows Terminal、WezTerm、Alacritty 可用环境。优先覆盖 Windows Local 与 Windows → Linux Remote，记录设备、终端、模式、构建、样本摘要、字符数和换行数。使用无敏感数据的样本，分开核对 Paste 事件与接收应用最终文本。探针仅限隔离进程，避免记录用户输入。
- [ ] 核对 Enter、Shift+Enter、Ctrl+Enter、Ctrl+J、Ctrl+M、Ctrl+S、Ctrl+V、Ctrl+Shift+V、Alt+V、Shift+Tab，重点防止提前提交。验证 Shell、Vim、Codex、内置编辑器和 Search 的相关交互。不得向用户正在使用的窗口注入输入或覆盖用户剪贴板。未能完整验证真实 GUI 时说明缺口和最短人工复核步骤。
- [ ] MA 审查实际 diff、旧行为、兼容性例外和负例。按 Catrice 记录 review，必要时原作业返工。更新对应规范及本任务 verification.md，区分合成、原生、端到端和未测结果。检查通过且无新风险后停止。不提交、不归档、不替换已有安装。
