# 1226 联合更新
herdr-workspace-integration-1226-unix 负责 Unix 与只读详情，probe 负责 Linux 原生 TUI 验收。旧预览 6663af3f 对照在 hack4fun 的 /opt/herdr-workspace/lab/run-f4AC4V6N/local-group-f6j9n609。普通 uid 1000 对 root:1000 的 0664 文件实际读写成功，0775 父目录可创建。10-preview.txt 同时显示截断的 Editing requires 和阅读器 Read only。初版探针因两处同名提示停止，未据此宣称按钮交互通过。已销毁设备。
RZfj5eNE 接线中途的旧测试和截断标记失败，ldH37pNU 剩截断标记，修正标题优先级并保留原断言。撤权弹窗会覆盖正文，探针改为关闭后再核对草稿。Y1qIW7dr 联合候选 run-6Z5kARIO 下 workspace_integration.py 的 local 和 ssh 分别通过 group、acl、hardlink、hardlink-acl、locked-parent、deny、revoke，14/14，均对照普通账号系统结果与磁盘摘要。短写和 ENOSPC 是平台层注入故障。原地写非原子，部分写或同步失败后先检查磁盘，不能假定自动恢复。

run-6Z5kARIO 的 workbench_reconnect.py 验证断线重连 kcg6vtse、旧客户端 znue0d16。workbench.py 验证刷新 hegpke76 和编码 bdxlt17g。初次 conflict scosjhci、old-server r7ruizzg 对遮挡中的草稿和旧通用错误提示作出错误假设，probe 第 5、6 轮改为先验证拒绝和具体提示，再关闭浮层核对草稿与外部文件。重跑 g5s3jduf、xtk1x4hn 通过。旧端比较使用已核对的 953c60c5 构建。详见同轮图片任务下 report.md。

a1GsJTyF 在 run-FNVGnF69 运行权限矩阵，13 项首次通过。ssh-acl-v4c56soo 帧 11 看见 grant.txt，单击后帧 12 仍在终端，12 秒未到达阅读器，未进入写入阶段。独立 run-9HTVUy5g 重跑通过，未断言首次失败的根因。该目录另有 reconnect xva8mgok、conflict _bnks2xp、old-server sptjwmly、old-client iazw_fk_ 均通过。旧版摘要 2e5f874a69c5363400394c18606b346e95ec49358330047afd5cc6a40ff748f0。Mac 第一轮 75 项含 13 个 edit 平台检查，覆盖竞争创建、写后外部追加、短写和空间不足，未注入真实磁盘故障。

最终 XPVwWgcO 的 mba 原生合并测试 78 项通过，过滤 4103。检查清单及日志见 .local/preview/integration-1226/mac2/tests.log。权限覆盖本机普通账号平台调用及故障注入，未在个人 Mac 上模拟管理员、真实多用户 ACL 变更或操控已有服务。
