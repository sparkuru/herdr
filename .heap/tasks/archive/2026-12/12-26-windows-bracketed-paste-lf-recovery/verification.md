# 联合更新 1226
Catrice herdr-workspace-integration-1226-paste 两轮 Codex gpt-6.3-astra medium，修改限 windows_vti.rs。主机 hack4fun，hako remote，fe38fc43 加单文件测试，禁用增量及 dev/test 调试信息。JFaISUX6 早期测试快照 vti_bracketed_paste 命中 6 项，执行 3 项后长正文失败。fSbwJQWe 完整测试快照最小混合正文 0/1，实际仅一 Paste，但 A/B 间保留四报告。修复后 xLtSEY3N 单文件 SHA-256 fb31c1de19988b3d762bbff6b43eff67b1f01d2699183c99df2a4d326590a7c0，cargo nextest run --locked --no-fail-fast 合并 windows_vti、bracketed_paste、single_ssh、remote_status、ssh_exit_255、identity_、bridge_cancellation、bridge_drains，147/147。日志 .local/preview/integration-1226/paste-{red,min,green}.log。
仅识别原始分帧混合正文中精确 66 字节，真实 ESC 完全相同的字面序列不可区分。137 组历史文件未读取，407 LF 是另一次历史实验。Linux 重放不证明 Windows GUI 或端到端应用行为。

Windows 实验使用 lab-aio 独立 KVM 差分盘，herdr-win01 AMD64，普通 tester。g6LfpM0V 主程序 064e24bc9f43529c510c63348705b12a0a3a1684508ad55070cc0cd8867f71c7。125 项中 123 通过，2 个本地复制失败。内置 PowerShell 无组策略，进程内 RemoteSigned。isolated_paste.ps1 第一轮无法定位子进程退出，第二轮确认控制台继承的 stdin 返回 Win32 6，第三轮独立打开 CONIN$ 和 CONOUT$，第四轮切换 ReadConsoleW。系统外层控制台对照在 Herdr 前即少 4 字节，中文、空行正常，Emoji 缺失。第五轮 -Bundled 核对两个运行库摘要并直接调用 ConptyCreatePseudoConsole。宿主把普通 LF 转为四报告，混合原样保留。两份输入通过真实客户端、服务、接收器后都得到精确 35 字节，3 CRLF、中文、Emoji、空行、无多余报告、无提前提交，手动单次 Enter 为单 CR，driver_exit=0。未用个人剪贴板。

最终 XPVwWgcO 的 herdr.exe 为 39d1c8ac9879f048b9a01929c5c67b9875bf4af485ec019698b926d85f090ee5。两次独立 PowerShell 内分别运行 isolated_paste.ps1 -ExePath <绝对路径>，随包模式追加 -Bundled。摘要留在 .local/preview/integration-1226/windows2/{pp2,ppsys}.log。随包模式完全通过。系统外层在 Herdr 之前的两个投影都报告 projection_missing_only_emoji=True，接收端其余内容精确、单次 Enter 为 CR，但终端全文断言失败，driver_exit=1。不能从缺失的按键报告复原 Emoji，也不能把该分段检查当作 ELYTerminal、Vim、Codex、Search 或编辑器真实 GUI 通过。

XPVwWgcO 的测试程序在 hack4fun、工作站归档、herdr-win01 均为 5381499fb45d19bb90446882affc92c7e2db66b0add0b1f9f86b649ac33d2f74。Windows 原生执行 tests2.exe windows_vti bracketed_paste workspace_local_copy file_preview_gif terminal_link remote_workspace_edit workspace_files::edit --test-threads=1，通过 142，过滤 3699，含 windows_vti 99 和 workspace_local_copy 10。

### ELY 运行库实机分段验证

vxworks-dev 恢复可达。只读核对实际加载的 D:\software\ELYTerminal\conpty.dll，Windows 签名检查 DLL 和 OpenConsole.exe 均 Valid，均为 1.24.2610.01001。SHA-256 分别是 5afea6c9480e2c7dfd195376dd10996b0ae25cdc6f014e6247fd8aedc8c34852 和 6f8e68dec4e8e5e15a54ecc8afa127b0e62139edc004ffbb4892125ff01d5737。独立接收器在 herdr-win01 KVM 编译，只在个人机新建的私有临时目录使用签名文件副本。独立 Job、控制台管道、合成输入。前两次仅到达外层，第二次定位到 portable-pty 的 psuedocon.rs:150。初版探针白名单遗漏必需的 herdr-conpty.json，导致临时副本不完整。补齐清单和两个架构的宿主摘要，不改产品。

第 3 轮已核验实际运行进程来自外层 ELY 和内层 Herdr 随包 OpenConsole。普通 32 字节被外层转换成 227 字节，出现 3 组精确报告，预编码的 227 字节原样保留。两份经 Herdr 后均收到精确 35 字节，三个 CRLF、中文、Emoji、空行完整，无提前提交，手动回车单一 CR。脱敏结果 .local/preview/integration-1226/ely/pass.log。临时目录已回收。未启动或操作 ELYTerminal GUI，未向用户桌面注入，也未访问系统剪贴板。

### 2026-12-27 windev-iidaro 恢复后复验

DESKTOP-PNR0UK6，AMD64，Windows 10.0.19045.6466，系统 conhost 10.0.19041.4522。使用核对摘要后的 Windows 候选 2 和同一 isolated_paste.ps1，独立控制台重放，未操作桌面。随包外层两组均保留 227 字节、3 组报告，接收端逐字一致、无提前提交、单一回车，退出 0。系统外层直接对照仅 16 和 13 字节，无完整报告，Emoji 投影未知，应用接收全文失败，退出 1。此机器无法把差异归结为仅丢 Emoji。不要在解析器中猜补丢失的字。已回收专用目录。见 .local/preview/integration-1226/windev-{system,bundled}.log。
