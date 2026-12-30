# 0081 隔离验证

2026-12-30。源码基于 46eed866，加本任务工作区修改。lab-aio 实际为 hack4fun，使用独立目录和 hako 的 Linux amd64、Windows MSVC 工具链。windev-iidaro 实际为 DESKTOP-PNR0UK6，Windows 10 x64 build 19045。仅在自建 HERDR_HOME 和临时测试包上操作。真实旧包 v0.9.5-sparkuru-patch-v0.8.0-0080，候选 0.8.1-0081，另用同源 0.8.2-0082 调试构建模拟下一次升级。0082 不作发布版本。

## Windows

- 用原生 Ctrl+B、F 打开 PORTS，输入 SSH 目标、远端 39181、本机 48932 和 Advanced 密钥，组内显示一条常驻规则。Windows OpenSSH 经隔离回环链路连接 lab-aio 临时 OpenSSH 服务。客户端半关闭后收到 check81PORTS-END。关闭全部客户端和测试会话后，监听进程仍为 12276，第二次完整回显成功。核验其路径属于隔离目录的 manager-<sha256>.exe 后模拟管理器异常退出，重新启动 UI 看到空心圆，端口无监听。rules.json 只保存 needs_identity，没有密钥路径。
- 实机执行 ports_manager::windows_tests::real_manager。4 次 128 KiB 二进制回显和 FIN 尾部、租约释放、冲突、转常驻、编辑、启停、删除通过。原生 ports CLI 在 48931 上新增、列出和退出。受限存储、缓存映像拒绝篡改、管道独占与背压 3 项通过。初次 256 KiB 测试超时，修正非阻塞管道单次写入量后原测试通过。
- windows_supervisor 的真实宿主抢占隔离、断连恢复、取消与超过 1 MiB 输出通过。windows_server_security 初次引用 Linux 编译器路径，改用相邻的完整包后端点权限测试通过。ConPTY 独立能力单测通过。
- 并发开启两份升级客户端，仅一份显示 Requesting terminal transfer。两个旧候选客户端均显示 reconnecting 并收到 RETURNED-10720。两窗格 PowerShell 10720 和 11712 的启动时间分别保持 19:48:22 和 19:49:54。左右 46 列，焦点 w1:p1，终端标识保持。另测 PID 7592 持续输出 880001 至 880075，交接后逐项比对无丢失、重复和乱序。
- 0080 服务不具备 ConPTY 在线交接能力，兼容接入保留 PID 11940。直接托管报告 direct_conpty，升级启动后仍是 0081 和 PID 3640。只读查询没有切换服务。同版本无进度。旧 0080 客户端不具备新增的重连逻辑。
- 手动交接保留 PID 1620，live_before_ready 注入后仍能输入。缺少 conpty/ 的包被拒，调试接收端 live_timeout 不发就绪信号，原服务继续响应，PID 3476 可输入且没有残留 pending。随后正常启动交接成功，确认提示已显示，仍为 PID 3476。

## Linux

- 无服务启动后两个独立终端并发进入同一会话，只有一次交接。原始客户端保持连接，Shell 64540 与前台 sleep 64979 不变，发送 Ctrl+C 后能输入并读回 PID。低版本客户端再次连接没有降级。
- 直接托管 76092 保持。混合会话先用隔离夹具将直接托管的会话交给启用独立托管的同版服务，再创建第二个工作区。状态返回 target_unconfirmed，正常启动高版本后，两类终端分别保持 79807、80016，均能输入。

## 项目检查与边界

- lab-aio 隔离工作区用 hako 运行 just check 退出 0，Linux nextest 5264 通过、23 跳过，维护和集成资产测试、Windows Clippy、文档契约 7 项通过。全量 nextest 编译后补了交互结果停留和 Windows 调试超时注入，补跑 just lint 通过，Windows Clippy 与实机超时、正常交接验证使用补改后代码。git diff --check 与 Heap 上下文校验通过。日志在 .local/dev81/。
- Linux 混合 Agent 身份由集成测试覆盖。Windows 使用真实 PowerShell 和连续输出，未连接第三方 Agent。未人工遍历鼠标菜单或全部 SSH 登录方式。未发布、未提交、未替换正式安装。已清理测试机临时目录、仅含临时主机的 SSH 记录、转发、回显容器和实验构建目录。

## 0081 发布结果

正式提交 642b35f2ded083c4c5d92d7b99a4a1c932b3d0eb 已通过 just check（5264 通过，23 跳过）、release-docs-check 和五平台打包校验。与 0080 相比，60 秒双轮采样后台 CPU 变化 −2.7%，前台 +0.7%。GitHub Release 504045682 正式发布时已核对 Latest、标签、正文与 14 个附件摘要。五台安装均回读 0081，四台 Unix 服务仍为 0080，Windows 服务未启动。本次归档沿用已有证据。
