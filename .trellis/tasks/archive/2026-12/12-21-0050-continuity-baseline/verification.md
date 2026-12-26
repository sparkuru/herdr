# 2026-12-26 基线

MA 和 herdr1226-baseline 均为 Codex gpt-6.3-astra medium。master 953c60c5 初始干净。hack4fun 上 hako remote cargo build --locked，herdr-build.voY7wrrv/baseline1226/herdr，dev 0.9.5，SHA-256 2e5f874a69c5363400394c18606b346e95ec49358330047afd5cc6a40ff748f0。just ci-tests 过滤 remote_workspace_transfer、live_handoff_preserves_pane_process_io、live_handoff_bad_expected_protocol、live_handoff_after_restored_failure 返回 0。覆盖真实交接与回滚，未注入确认丢失。

隔离 SSH 和 tmux 130×40，/opt/herdr-workspace/lab/continuity1226-GsRjJvyG。下载 continuity-bd69ge5d，上传 continuity-3mhr2rkm。各自 events.jsonl、summary.json、07、09、13、17、19、30 帧可核对。第一次下载使用探针开发版 0bee55a1，上传使用 e8a5ac08。两端程序一致，A 的 Shell PID 304、/dev/pts/1，均为单次连接。mark1 和 mark2 先选中，切走后均丢失。16 KiB/s 下 128 KiB a.bin 已写 8192 字节，b.txt 排队。切换至 B 后临时写入消失，返回无历史，两个目标均不存在，源和 B 未变。未直接测量内部请求 ID 和代次。

跨层风险评审：FileConnection 焦点重置清 token，浏览器清历史和队列，服务端目标随焦点变化。不能只保留 UI 或跳过 owner。增加显式批次范围授权，绑定原运行时和根，真实换根仍撤销。保持未知提交不可重试，旧端继续严格校验。控制组与断线另记。

隐藏对照 continuity-chsweaq9，a.bin 和 b.txt 摘要均匹配，随后换焦点历史消失。原基线源还原至独立快照 herdr-build.vjdEVeku，nextest 6c0a13b3-74c8-4a44-b1d0-504ab4045220，断线保持服务、原进程及脱离期间输出 3/3 通过。herdr1226-baseline 第一轮验收通过，复用探针验证修复。

## 实机复测
4de8345a，wb1226-PkCkklNk 下的 continuity-*。上传扫描后核对 131079 字节再确认。上传/下载晚返回 splspoah、ln8q4w43，早返回 tl7ty91f、0pt6i62m 均正确落盘并保留勾选和两条历史。取消 feq95g9a、ghi3cqm_ 均无目标，取消历史保留。真实换根 roz7j7a8、bne1nfqx 均未发布，无打开的部分文件。见 [集成记录](../12-26-workspace-workbench/verification.md) 的本地拖动证据。
