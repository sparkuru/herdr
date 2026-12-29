# 0071 稳定候选验收

## 来源与范围

- 本地 master 提交 `e4146ac861578d9b24d56ff83667bf0cc04d173a`，比较基线 `v0.9.5-sparkuru-patch-v0.7.0-0070` 的 `8c763b6612fd6a0737e222fafff5fd5e65ea194b`。范围包含 0070 归档和本轮已验收的源码与记录。本任务及构建工具未进入提交。
- 构建主机 lab-aio 实际为 hack4fun。独立 Git 检出，用 SHA 和工作区状态确认来源，输入与通过回归的内容核对。Rust 1.96.1，Zig 0.16.0，HERDR_FORK_VERSION=0.7.1。
- 本轮只准备本地候选。不更换安装、不重启默认服务、不创建标签、推送或发布。

## 回归与互通

- `./hako remote just check` 通过。fmt、Clippy、nextest 4821 通过 21 跳过、174 项 Python 维护测试、hako、架构和集成检查、Windows 交叉检查及文档测试。fork 不含上游工作流。
- `./hako just release-docs-check` 首次缺少历史标签，已向隔离检出补入本地既有标签，核对历史提交后通过，见 docs2.log。
- Linux x86_64 的 0070 和 0071 二进制 SHA-256 分别为 `9729eaded4b03546a7e0c3e9f4dedd994ce40e1e1b39965b0c0ee659fda715fe` 和 `52802500f48b3540ee5e272b0e3349dd75caf3fee0c447c6c86b15573590973f`。
- 独立会话双向连接、终端读写、服务崩溃后重新认领存活子进程均通过。双向冷启动恢复工作区、目录、终端偏好及新 PTY 读写通过。跨版状态提示 stale，restart 为 false。仅检查交接能力，未执行在线交接。compat.log 与 upgrade.log 均确认没有残留探针子进程。

## 交付核验

- Catrice 的 OpenCode 默认作业 prepare-0071-pack 负责构建与解包工具，prepare-0071-perf 负责跨版本和性能探针，prepare-0071-notes 负责说明草案与清单生成。主会话负责核查、远程执行、交付和说明定稿。
- dist/0071-e4146ac8/ 的 upload-manifest.json 含七个压缩包和七份同名 .sha256 的绝对路径及摘要。remote.sha 的 14 项均与本地一致。分别核对 BUILD.txt、锁文件、许可证清单、解包校验及权限。Full 使用 Windows ZIP 加四个 Unix 包，已由 release_full.py verify 验证。
- Linux x86_64 原生、Linux aarch64 经 QEMU、Windows x86_64 两种格式经 Wine 执行 --version。Windows ZIP 和 tar.gz 解包后 326 个文件内容一致，包含 ConPTY。macOS 双架构仅静态校验 Mach-O 和版本。未在 ARM、Windows 或 macOS 真机测试。
- Release 渲染规模基准默认文件系统通过 7/8，余下一项明确要求 CoW。用同一测试二进制将本次临时 Btrfs 卷挂入隔离容器 /var/tmp，单项通过后已卸载。保留图像源时 1/15 窗格中位数 1030/1082 µs。
- 首轮与交叉构建并发，后台 1/15 工作区合成 424/482 µs。结束构建后单独复测 render_scale_profile，客户端合成中位数为后台 406/458 µs（+12.8%），同工作区活跃窗格 458/461 µs（+0.7%）。0070 历史记录对应 404/404、447/446 µs，非同期测量。
- 使用 0070 发行验证保留的 release_perf_smoke.sh 和 case 脚本，适配 fork 的隔离 HERDR_HOME 和 socket 路径。已比对候选压缩包内程序与被测程序。10 秒两轮交换次序，hidden50 从 8.350 到 9.700（+16.2%），visible30 从 19.750 到 19.850（+0.5%），通过门槛。因隐藏输出波动，追加 60 秒采样。
- 60 秒正反两轮通过。hidden50 9.174 → 8.958（−2.4%），visible30 18.567 → 18.965（+2.1%）。meter.csv 显示隐藏输出客户端约 0.13–0.15 个 CPU 百分点，短样本增加未复现。可见输出客户端均值约 16.54 → 16.88，服务端约 2.04 → 2.06。
- lab-aio 五个任务隔离目录均已清理，未留下本次 tmux 会话。三个 OpenCode 作业第二轮验收通过，Catrice 已结束。任务待审阅发布说明，正文校验 e530ab80628bdbfee3b3b95fdbe63b7ebab16065767470a1755a2146ffd186d7。Trellis 两份上下文各 7 项校验通过，architecture.md 超过自动注入大小限制。

## 用户确认正文并另行授权正式发布

2026-12-28T10:46:17Z 发布 [0071](https://github.com/sparkuru/herdr/releases/tag/v0.9.5-sparkuru-patch-v0.7.1-0071)，GitHub Release 500710339。用户修改后确认的正文 SHA-256 为 `249efb703294ee96b5b4ebb59613fd2c4c203f69e24de53cc6a4623bf7cdf563`，取代候选阶段摘要。仅推送 0071 附注标签，指向上述构建提交，未推送分支。草稿和公开后两次校验标题、正文、七包和七份摘要文件的文件名、大小、上传状态及远端 SHA-256 均一致。回读确认 Stable、Latest。证据见 dist/0071-e4146ac8/logs/api-{draft,published}.json。
