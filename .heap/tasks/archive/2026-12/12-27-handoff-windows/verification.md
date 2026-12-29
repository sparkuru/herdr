# Windows 候选
life1227-win、wire、accept，Codex gpt-6.3-astra medium。hack4fun 上复用已有 SDK。85Yr5ANt 修复平台条件后 just windows-lint 通过。独立 KVM 差分盘 herdr-win01 AMD64 tester，真实 SSH 普通账号。测试使用原有核验过的 ConPTY 包。首次原生测试 1/2，因交叉编译路径不适用，改为相邻程序。AfoALcTK 0.9.5 SHA-256 94a5c2477997404d04f6447971c0713c58efb51834befd246365402fa63e2884 上 hosts.exe --include-ignored --nocapture 2/2，含独立宿主、断开、代次和输入。早期 CLI 探针 WMI 0x80041003，待修复。尚未验证整目录覆盖。

UM7JHb5s 独立启动后宿主 2/2，原生 crash 第二次输入前混入 NUL 和 DA，修复历史回放应答。ntu4lsoO 两项回归通过，来宾 C 盘私有目录 m1e，原 PID 4648，主服务 5788 → 5284，输入 1 → 2，stop 通过。两个早期 --all 案例末项 Windows RmGetList 访问被拒，三会话回滚后实测 online，再逐一 stop 成功。
ACjm1nh8 加 handoff.rs 空池、worktrees.rs 错误分支修复，普通用户 m1j，0.9.5 d9615ad81b64f07a9d8ee937a024a96706a7c2b762b64b5c3d7f8123b548ee9e → 0.9.5 fdb8dab7711d041f16de9f083890999faea9af0ff168a514997fe0cba1397ca0。RmGetList 拒绝后通过文件使用者和独占打开核验。实际覆盖 herdr.exe、conpty.dll、清单、x64 和 arm64 OpenConsole 及 notices，更新文件核对摘要。默认、project-a、project-b 三个模拟 PID 1984、2764、2944，脱离期间超窗后继续推进，接管后第二条输入精确一次，stop 成功。普通账户 WMI 受限，未提权。早期 m2r 正常重启后原 boot GUID 重复，未通过，待换用内核启动实例。

## 最终 Windows 复验

0a1ec886，0.9.5 SHA-256 73dc6af9c1dff287ccb1b018f89c60307b028305ce46fe6141d6c8908b379ba3，独立来宾 herdr-win01。hosts.exe --include-ignored --nocapture 两项通过。m65 project-a → project-b，终端 term_5e6cab2504d14e2849ac9bdf18f471af0000000000000001，模拟对话 b915022b751c4f91。原 PID 5556，进度 1255 → 1260。正常启动周期 13442861089500 → 13442861721500。重启前三个私有副本前缀 1bf0、9565、b092 全部回收。首次普通启动和目标单份恢复通过，PID 4276，输入仍为 7 次，发送 blocked_cold 后 8 次，进度 1780 → 1785。agent terminate 和 stop --all 后无测试宿主、无镜像目录，index.entries 为空。跨会话释放时保留一条 pane child wait failed / not connected 日志，原进程在交接后仍推进。正常停止未新增该错误。后台清理只处理可核验的旧票据，证据不足或清理被中断可能保留目录。
