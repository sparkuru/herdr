# 0080 现场依据
- 46eed866。src/remote/ports.rs:70,177,315 非 Unix 返回 unsupported，现有 Unix 接受本机 TCP 后启动 ssh -W 并接入标准流。src/ports_manager.rs:8 和 src/platform/ports_manager.rs:10 使用 Unix 传输与文件身份。Windows OpenSSH 9.5p2 帮助列出 -W 和 -L，尚未做数据往返验证。
- build.rs:2–8 启用 Windows x86_64 独立托管。src/platform/windows_supervisor.rs:290,326 有限缓存，runtime.rs:93 校验宿主。src/platform/windows/handoff.rs:208 的 reserve_source 要求运行映像与协调程序相同，必须保留此身份检查。src/server/headless/handoff_preflight.rs:125 非 Unix 拒绝在线交接。已有延迟交接无法证明新程序可自动接管。
- src/server/autodetect.rs:310 本地启动入口。复用 12-30-startup-handoff/prd.md 的进度、版本、并发和失败边界，交付统一由本任务追踪。历史 0080 不能假定具备 Windows 新协议。
- 2026-12-30 windev 名称解析失败，跳板 dev@192.168.9.24 SSH banner 超时。hack4fun 有 /dev/kvm、QEMU 及 /opt/herdr-workspace/lab/windows-zSb2kBiG/windows-x86_64，49272 未监听。未启动、未验证来宾。按 scripts/server-lab/README.md 核实身份后使用一次性差分盘。个人 Windows 机器不用于测试。

- 后续已核对 windev-iidaro 通过 pve-iidaro 到达 DESKTOP-PNR0UK6，账号 desktop-pnr0uk6\dev，Windows 10 x64 build 19045，OpenSSH 9.5p1。优先使用该测试机。该账号不能解析 lab-aio，转发实测需在隔离环境指定已核对的测试目标与身份，保留用户 SSH 配置。
