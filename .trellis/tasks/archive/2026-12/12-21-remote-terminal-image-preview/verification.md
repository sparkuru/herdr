# 1226 联合更新

## 2026-12-27 单项复验

在 hack4fun 复用 w27bjsQ8 的 release/deps/herdr-757656229d7a8985，SHA-256 为 9fff38c71ed9e988ef5290328727c5792717d37926591c5ce611068f2e18fdc4。原镜像 rust:1.96.1-trixie，独立无网络容器，UID 1000，2 CPU，4 GiB 内存，临时 4 GiB Btrfs 挂到容器 /var/tmp。先用 cp --reflink=always 和 cmp 核实克隆，再用 --exact server::headless::tests::native_graphics::native_file_render_scale_profile --ignored --nocapture --test-threads=1。命中 1 项，通过，过滤 4205，2.07 秒。160×48、800×480 图，保留源时 1/15 窗格中位数 914/1080 µs，P95 为 966/1162 µs。该轮与原 7 项合计覆盖 8/8，环境不同，不能直接比较两轮时间。未改断言。已卸载并核实 loop 释放，回收镜像与临时工具。见 .local/preview/integration-1226/cow1227.log。

## 2026-12-26 联合验收

herdr-workspace-integration-1226-images 和 probe。旧 Linux 预览 6663af3f 在 hack4fun 的 /opt/herdr-workspace/lab/run-f4AC4V6N/ssh-shell-png-kel9rtt2 复现异根。Files 位于 repo，Ctrl 点击 /home/tester/plain/blue.png 后 17-failure.txt 显示 Remote image preview unavailable，已回收设备。远端 547S81dX 生成 Cargo.lock，仅 gif 0.13.3、weezl 0.1.12。vV6sZpda 新增测试发生 E0507，原作业改为借用 base64。
RZfj5eNE 遇到测试未识别 Registry Drop 的 Detach，已明确处理该消息，仍严格断言图片请求。ldH37pNU 的本地探针原来要求远端 Transfers，已按端点分开。Y1qIW7dr 联合候选见 integration.md。hack4fun run-6Z5kARIO，Local 与 SSH 分别通过 workspace-gif、shell-png、shell-png-same-root、shell-gif，8/8，终端原生缩略图与受控时钟、模拟 Kitty 输出分开计。未操作用户 Agent CLI 或实机 Kitty。

候选 2 的 run-FNVGnF69 复测 8/8。相同目标和异根的真实终端路径打开 PNG，WORKSPACE 和异根终端分别打开 GIF。按测试框架支持范围，Kitty 及有限循环等行为由受控时钟和输出断言验证，不推断 Agent CLI 或后台真实传输并发。详见 [交付报告](report.md)。

性能重测。bn72aPK7 默认容器编译优化测试时 rustc 收到 SIGKILL。复用缓存，w27bjsQ8 核对容器挂载后仅将该临时容器内存和内存加交换上限升到 9 GiB。原始 just bench-render-scale，不改优化与断言。8 项执行，7 项通过，native_file_render_scale_profile 在 src/server/headless/tests/native_graphics.rs:1061 要求保留 CoW 源文件但实际走解码回退。宿主工作区 ext4，/tmp 为 tmpfs，未发现已挂载的 btrfs 或 XFS。没有改变宿主文件系统。结果详见 bench2b.log 第 54 和 75–131 行。控制时钟和 Kitty 输出测试包含 file_preview_gif_refreshes_both_outputs_and_releases_on_disconnect，未对真实用户终端采样。
