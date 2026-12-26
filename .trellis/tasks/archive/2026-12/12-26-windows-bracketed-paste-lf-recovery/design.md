# 根因、决策与兼容性

## 两份独立证据

上一轮诊断报告（未在建任务时重跑）使用 vxworks-dev、ELYTerminal 0.2.11、ConPTY 1.24.2610.01001、Herdr 0046 ec50fc1c、Debian、Codex 0.180.0。Windows 实测合成正文 6129 字符、14071 字节、407 LF，进入 Paste 后为 32584 字符、40526 字节、407 组报告、0 LF。Linux PTY 内单独重放后 Codex 持久化 5722 字符、13664 字节，恰好少 407 LF。VT 探针为有效对照。尚无同一次 GUI → SSH → Codex 的完整捕获，触发间歇性的原因未知。

建任务前独立核验的 /tmp/tmp/prom.md 是另一份故障样本。SHA-256 为 5e3fdaa4b30c5234fe27471d52c32da9001dee245cc10181eac47de971aadab1。原文件 17255 字节，137 组连续四报告、1 个真实 LF、0 CR。只替换这些组后为 8350 字节、138 LF、无剩余 ESC。该临时文件可能消失或变化，不要修改、执行或提交正文。测试用下述合成字节即可独立复现。

## 推荐方案 A

在 src/client/input/windows_vti.rs 的 WindowsInputPump::process_raw_events 内沿用已完成分帧的 RawInputEvent::Paste 兼容路径。首选小改 decode_windows_terminal_paste_enters，必要时按职责改名。下列为 Rust 字符串转义，运行时每个 `\x1b` 是一个 ESC 字节。

- 原有 CR 对保持原义，`\x1b[13;28;13;1;0;1_\x1b[13;28;13;0;0;1_` → U+000D。
- 新增 LF 仅接受下面完整、连续、顺序和字段完全一致的 66 字节 → 单个 U+000A。

```text
\x1b[17;29;0;1;8;1_\x1b[13;28;10;1;8;1_\x1b[13;28;10;0;8;1_\x1b[17;29;0;0;0;1_
```

用原始 VT 开始和结束标记包围 A + 上述 66 字节 + B，预期恰好一个 Paste，正文为 A、LF、B。混合文本使 decode_win32_paste_payload 的全载荷识别退出，旧回退仅识别 CR 对。仅含完整报告的载荷可能已由前一路径成功处理，不能只测纯报告。

保持 WezTerm 全载荷优先级和 paste_from_win32_key_records 的来源区分。已由 Win32 记录还原的正文不要再套用新增 LF 规则，尤其覆盖双层编码的字面报告；原有 CR 回退行为单独保护。只处理完整 Paste，避免修改分帧器、在原始按键流匹配或把还原出的 LF 重新解释成提交键。无匹配不额外分配结果字符串，首个匹配后按需分配，线性扫描、保持 UTF-8 边界，不循环重建全文。

含反斜线的可见文本必须原样保留。若用户有意粘贴真实 ESC 且整组字节与捕获结果完全相同，仅凭混合载荷无法区分，应明确记录这个狭窄例外，不承诺绝对无歧义。其余修饰键、扫描码、重复次数和不完整组合不扩展匹配。新变体需要独立实机证据。

## 依据与替代方案

- 0032c3b4 增加 Windows Terminal CR 对；fc86d866 增加 WezTerm 完整配对解码。方案 B 的通用混合解码容易误改协议日志和真实用户文本，暂缓。
- 01a9733f、32503f81 针对 Ctrl+S、Alt+V 等信息丢失先后切换本地及入站 SSH 默认值。e7e3dfa6 修复 VT 模式恢复。5c61d8ec 恢复 Win32 默认值，Windows Terminal 1.24 普通 VT 曾将物理 Shift+Enter 折叠为 CR。a124eed7 重构输入读取和按键编码。方案 C 仅作隔离进程对照，勿修改 terminal_setup.rs 默认值。参考 [4133](https://github.com/herdrdev/herdr/pull/4133)、[4148](https://github.com/herdrdev/herdr/pull/4148)、[4295](https://github.com/herdrdev/herdr/pull/4295)。
- 对照 src/raw_input.rs、src/client/input.rs、src/server/pane_input.rs、src/pane.rs 及 src/platform/{mod,windows}.rs。Unix 目标透传，Windows PTY 原有 CRLF 处理不变。Codex 清理 CSI 可解释末端表现，客户端事件本身已经能证明异常。
- 如兼容性回归，单独撤回新增 LF 匹配及相关接线，保留已有 CR 与完整报告路径，不涉及协议、安装和数据迁移。
