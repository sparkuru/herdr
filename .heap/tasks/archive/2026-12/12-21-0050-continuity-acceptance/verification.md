# 0050.07 联合验证
herdr-build.ckvTMowl 的 d4a3793e，/opt/herdr-workspace/lab/wb1226-4PD7QnXY，0.9.5 同构建两端，隔离容器。脚本按容器 ID、标签、挂载、UID、进程映像、命令行、启动时间和 pidfd 校验。每轮保留 summary.json、events.jsonl 和终端帧。
- 客户端退出，上传 0iomf5kn、下载 5qi7ndwy。首次下载 d1zr7fda 等待正文的绝对路径，持续输出已将其滚出，改为文件树与 /proc 实际目录独立核对。
- Server 崩溃，下载 6yl4tgoo、上传 v8u4eji3。共同前缀 32768 B，重连后推进到 49152 B，发布 a.bin 和 b.txt 各一次，原目录、B、Shell、TTY、变量及连续输出校验通过。下载服务 PID 196→634，Shell PID 348，TTY /dev/pts/1，ticks 30→34→75。
- 首次主动交接 bosd70ju、o7fks97q 和来源变化 094u9c32、njqhdqoc 功能断言通过，但与全套测试的同 UID 临时进程重叠，主机进程比较失败。未忽略检查，待独占复核。

## 独占复核
上传、下载顺序分别如下。wb1226-4PD7QnXY，原摘要不变。主动交接 nmx2zqef、71dicvtt，来源变化 putlv2jj、0a2ke8qj，取消 fjflk7ug、hnv4zpo8，过期 i0497isy、34iuil5a，丢回执 _4soyp0u、83rpbbyf。上传四次提前断开没有命中服务已提交窗口，未计通过。最终在核对 SSH 桥接写入和进程身份后暂停客户端，服务端双记录确认后中断，重连后核验两个文件分别只发布一次。共 7×2 个有效场景，均通过且设备 destroyed。证据在 .local/preview/workbench1226-HcUbyODB/recovery/recovery-*/，包括失败记录。混合版本见工作台 verification.md。未将 Linux 专属的 Supervisor 与续传能力推断到其他平台。

## 2026-12-26 故障时机补验

使用 hack4fun 的 `/opt/herdr-workspace/lab/close-o3CD11e2`，双端为 37vV8462 的同一 Linux x86_64 预览 0.9.5（6663af3f4e5160c3f9e46694b9dcf54016105479168334d507f23d670850693b），脚本 scripts/server-lab/transfer_recovery.py（10139f17c5d58c889bb890054c76e3f47ad79be9a321b829418c52c91dd77134）。工作站记录位于 `.local/preview/close-GyhleDVn/recovery-<编号>/`。表中首文件中途来自上文 0050 联合验收的同协议初验构建，后两列均为本次补验。

|方向与故障|首文件中途|第一项完成，第二项 Open 尚未送达|最后一项 Finish 应答尚未送达|
|---|---|---|---|
|上传，客户端中断|0iomf5kn|7hjdesa_|wfoj9xyl|
|下载，客户端中断|5qi7ndwy|pvxcaxyx|gn7tyjd_|
|上传，服务崩溃|v8u4eji3|cltdm8kj|12p11e9z|
|下载，服务崩溃|6yl4tgoo|re2iydus|23g84a20|
|上传，主动交接|nmx2zqef|hroz1w_g|ocdt2_w5|
|下载，主动交接|71dicvtt|_h829lj_|4w_os11i|

仅在一次性服务容器中暂缓目标消息，不伪造回执，不改变产品。用双端持久化记录和独立文件发布事件确认实际命中时机。上传最后回执前服务端已发布两个文件，下载对应时机为服务端已完成、客户端尚未本地发布第二项，下载在本地发布后无额外网络确认。

补验的 12 个场景分别先在 B 检查异根、同根，再回到异根。B 的 Shell 和目录经核对，勾选未串用，任务记录未推进。返回原 A 后核对 PID、TTY、变量、连续输出、两次输入、历史、两个摘要及文件各一次发布。12 个场景均通过，隔离设备已回收，主机对照未变化。三种时机、三种故障、两个方向共 18 个组合。另保留前轮的来源变化、取消、过期及首文件回执丢失 8 项。仅在双端 Linux 且显式启用 PTY Supervisor 的条件下确认此恢复能力。
