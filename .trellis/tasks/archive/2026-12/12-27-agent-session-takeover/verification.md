# M5 接管验证

Linux herdr-life-linux Debian 13 tester，5vjSRRoB 0.9.5 79cf52984ba829f11bfef491c6969ffa889c34ab698e02321fe7db15f8fa8239。原生探针 takeover 命名会话间维持 1554 /dev/pts/0，模拟会话 53f1767f93d8448b。before-takeover 从 default 到 project-b 保持 1941 /dev/pts/0，回调、源停止与重启、目标热交接通过。ACPI 关机后 boot e158be71 → d04dd798。after 仅 project-b 恢复 fbc60babee0c4844，788 /dev/pts/3，输入仍为 7 次，验证回调后 8 次。稳定终端标识 term_8f18b06ee9b31f528122fd86b1585a960000000000000001。

vaWEJyWX，Linux x86_64 0.9.5 SHA-256 1a7f1eeb6af28f38dc11ff15eef29f6bd826571fe07306158f4f84c6a5bf81e0，project-a 到 default，模拟会话 e5092aa2cb114055。挂载、源停止、重启、目标热交接时维持 1122 /dev/pts/0，boot d04dd798 → fe8e2709 后仅 default 恢复 819 /dev/pts/3，输入计数 7 → 8，显式终止通过。Windows 同一批 9b9f31067fbc54c0c5044c223814507144a228255b1b16802230aa28b741f7c9，宿主测试 2/2。m62 project-a 到 project-b 维持 5452，启动周期变化后首次客户端过早退出。重开后 project-b 唯一恢复 3888，输入 7 → 8、回调和终止均通过。未将重试计为首次启动成功。

故障修复由 life1227-transfer、takeover、audit、e2e 执行。m6 修正 Windows 协调锁打开顺序，m61 观察到 PowerShell 进度文件读写互斥导致模拟进程自行退出，改用共享读写及连续进度。保留断言，重新创建 m62。

Windows m63 0.9.5 9a84978026dd789204b1578d019edaaa224e2b8bf89156c097991406fc35a6e3，两个命名服务成功恢复，初次创建 default 仍超时，重启客户端后通过。m64 0.9.5 9bae72ed433326670ce6fba2edc5d55a99622aa92a4348e80b732c61505bdc21 允许首次托管服务等待最多 120 秒，控制 RPC 超时不变。project-a 5892 保持原进程，移入后台后关闭原工作区，重新挂载到 w2，随后 project-b 控制 w1:p2，回调、源停止重开及目标热切换通过。正常重新启动，FILETIME ms 13442860677500 → 13442861089500。首次普通打开成功，自动恢复 68aa38daf5a14c1e，PID 6076，输入 7 → 8，释放后 index.entries 为空，原用户全部测试宿主退出。核验发现三个旧启动周期的镜像目录残留，另见 Windows 清理复验。
