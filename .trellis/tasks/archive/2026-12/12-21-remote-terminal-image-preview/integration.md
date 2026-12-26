# 联合验收进度
master fe38fc43，保留两份未跟踪任务。本轮 Catrice herdr-workspace-integration-1226，下表为作业后缀。日志在 .local/preview/integration-1226/。历史基线见 archive/2026-12/12-26-workspace-workbench，不能替代本轮结果。

|范围|所有权及下一步|验收门槛|
|---|---|---|
|A paste|windows_vti.rs，JFaISUX6 红测|mapper、pump、来源、实机分列|
|B ssh|只读矩阵和风险评审|隔离验证认证、信任、status、重连|
|C unix|平台 edit 和阅读器交互|原件身份、拒写、部分失败、草稿|
|D images|图片协议、服务、客户端和解码|异根、迟到、GIF、隐藏、旧端|
|E copy|D 完成共享文件后串行|绑定、批量、冲突、焦点和刷新|

风险评审。跨层变更涉及输入投影、未保存数据、可见窗格和 JSON 能力。以 endpoint 冻结测试、workspace_files、remote_workspace_edit、terminal_link、file_preview、workspace 及 vti_bracketed_paste 为特征测试。保留 0050 批次授权和独立草稿。平台权限见 Unix 设计。GIF 与链接仅在单独声明后发新请求，浏览根不参与链接授权。复制仅本机显式确认，必须排除远端占用 Local 槽位。按功能同时撤销新增收发和协商，不变更旧端方法或摘要。整体通过前不标完成。

MA 与 ssh 作业 roundtable 结论已采纳。保护 remote_workspace_edit_maximum_blocks_and_lost_receipt_never_replay、terminal_link_preview_rejects_substituted_or_stale_targets、remote_workspace_transfer_refresh_preserves_selection_and_expansion。A 两轮及 147 项通过见对应 verification。B 第二轮修脚本。C、D 和 E 后台独立实施，E 接线等 D。设备状态与历史构建不得用于替代新候选。

## 过程快照
- 547S81dX 生成 Cargo.lock。vV6sZpda 编译测试守卫错误，RZfj5eNE 图片和编辑中途快照 63/67。ldH37pNU 包含 A、C 第二轮、D 第三轮，复制尚未接线。测试 68/69，遗留原截断标题断言，Unix 第三轮修复。二进制 SHA-256 0f7f541419c3ae1299dae847bdf6bbda931e0fd455283cf22a161cf78200273f。开发配置关闭增量、调试信息及 dev debug assertions，保留测试断言。实验目录 hack4fun /opt/herdr-workspace/lab/run-ipbok7Mg。kt6QSu1A 已有 E 第二轮，早于 C 第三轮。
- 设备基线。工作站 apne3-ops-bastion-04 旧预览 0.9.5 6663af3f，默认服务 0050，报告 server_binary_stale。lab-aio 为 hack4fun x86_64，安装及默认服务 0050，摘要 8ecf60b1。两端均 generation 1、协议 22，Files、文本、高亮、彩色缩略图、Git 和搜索可用，Kitty 未探测。mba 为 ec2-i-ap-northeast-03 arm64 macOS 14.8.9，非交互 PATH 找不到 herdr，~/.local/bin/herdr 为 0050，e2dc68c5，服务运行，搜索仅字面。windev-iidaro 为 DESKTOP-PNR0UK6 AMD64，OpenSSH 9.5，where herdr 无结果。windows-iidaro 为 vxworks-dev，0050，存在 ELYTerminal，未接管桌面。
- 已确认本机与 lab-aio 体验 repo 均有已暂存、未暂存和未跟踪文件，plain 为非 Git，README 与 RemoteDemo 已存在。保留默认安装与会话。

## 联合候选 1
- kt6QSu1A 含复制测试，旧测试产物仍被复用，命中 0 不计通过。qqydcGad 取回 rustfmt 输出 4 文件。Y1qIW7dr 在远端 touch src/main.rs 后重新编译，fmt 通过，84/84，Nextest c84dc1ba-1d10-4dac-ac2c-83f78319b35f。源码清单 .local/preview/integration-1226/source1（src、Cargo.toml、Cargo.lock、build.rs）摘要 15b0ad6bb94572c939e95a2de5dfcc31827eaa4cc94e6b3a83f93963c10f31a0，逐项与 Y1qIW7dr、cIZc0dTC 一致。设置 CARGO_INCREMENTAL=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0，开发主程序 CARGO_PROFILE_DEV_DEBUG_ASSERTIONS=false，just check 还原默认断言。
- Linux 主程序 .local/preview/integration-1226/candidate1/herdr，0.9.5，SHA-256 3e6088f1c9b1118e6a61d17a49051ccdc205881dfb019f74fbe2db8348c032a4。原生隔离实验目录 /opt/herdr-workspace/lab/run-6Z5kARIO。24 项 workspace_integration.py 全部通过，另有认证 4 项在 run-ffG4cfsv。下一步检查 check1.log、跨平台构建与设备，性能基准，按结果 review 和 end。

## 候选 2 进度
- 候选 1 的 cIZc0dTC 完整 just check 通过，4609/4609，21 跳过，Windows lint 和文档契约通过。g6LfpM0V Windows 125 项中复制两处失败，Mac 75 项通过。保存机器额外认证已复现并交回，详情见各任务 verification。旧系统外层 ConPTY 发生 Emoji 丢失，随包对照完整通过。
- copy 第 3 轮和 ssh 第 7 轮后，wSqQxMvW 格式失败，qJex6P1Q 单文件仅空白变化。a1GsJTyF 和 IgOdkCw2 逐项匹配 source2，摘要 ee02208464164c8035fc5aaef5dc981bd784b442159f848ab2c53ae88513817e。Linux 0.9.5 89055c7032a424cfbeecffffe717dfd8e14028ba0ad17544a5f3d578215ba7e4，.local/preview/integration-1226/candidate2/herdr。
- hack4fun 实验目录 /opt/herdr-workspace/lab/ 下 run-qJBL2tA4 认证六项通过。run-FNVGnF69 24 项中 SSH ACL 等待预览失败，run-9HTVUy5g 单独重跑通过，重连、冲突和旧端两侧均通过。Windows 实验为 w1226-6cgRjHpA，新建独立差分盘和固件 TPM 副本，限定 127.0.0.1:49272，固定实验密钥。Mac 仅 /tmp/herdr1226-9dxXss69。
- 作业新增 winssh。下一步核对 check2、windows_client_status 和 windows_probe、跨平台候选 2 及测试、bench-render-scale、设备回收、各作业 review 与 end 及报告。各任务保持 in_progress。

## 最终核对
- check2.log 的 IgOdkCw2 全套成功，4612 通过，21 跳过。XPVwWgcO 和 Linux 候选 2 同源码，Windows 142/142，macOS 78/78，构建摘要见 report.md。Windows 第三次实验源码已精确撤回并核验 source2。绝不使用 windows3 作为交付构建。
- 已回收 72 份实验 summary.json 至项目忽略目录。Windows 0040 目标 probe-ise7d2vs 的前台服务已停止并确认 not_running。Windows 客户端最后一轮 windows-status-ujrgh494.json 有重定向拒绝超时，见 SSH verification。Mac 临时文件已回收。另增加仅用于 ELY 运行库隔离检查的 ely 作业。
- 优化基准 w27bjsQ8 同 source2，CoW 断言失败，120×40 的 1/15 活动窗格可见时中位数增加 6%，隐藏时增加 12%。证据见 report.md。所有未全面覆盖的平台项保持 in_progress，不以局部作业通过代替整体完成。

收尾。vxworks-dev 恢复后独立 ELY 库重放通过，真实 GUI 未操作。KVM、个人机和 Mac 本轮临时资源已回收。Catrice 九个作业共 40 轮，逐轮审查，任务 end 统计见 .local/preview/integration-1226/catrice-end.json。详细矩阵、命令、失败、回退和各项链接见 [交付报告](report.md)。

## 12-27 增量验收

herdr-acceptance-followup-1227 的 keyprobe 负责双版本原生 SSH 对照，winlog 负责 Windows 捕获与最小重现，faststatus 负责验收脚本。原任务与未跟踪内容原地保留。MA 核对实际模型和代码、控制设备及验收。入场时 source2 逐项一致。CoW 复用同一优化程序，仅更换 /var/tmp 文件系统。windev 恢复后使用 windows2 验证外层输入。Windows 修复使用另一独立路径，不能将候选 2 全套数字计入新 Windows 构建。具体证据见各项 verification.md。

本轮 Catrice 已 end，keyprobe 1、winlog 5、faststatus 1 均按限定职责核验，实际 Codex gpt-6.3-astra medium。统计 catrice-end1227.json，未缓存输入 105996，输出 21682。修复后以 windows5 和 Linux candidate2 执行 9 项与快速 3 项，日志 full1227.json、quick1227.json。仅测试修订见 win6.log 和 SSH 记录。
