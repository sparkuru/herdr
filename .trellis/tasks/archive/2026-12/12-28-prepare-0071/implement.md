1. MA 审查工作区、八项归档、暂存范围和构建输入，远端 hako just check。确认提交内容与通过检查的输入一致，按授权本地提交。核对 Git SHA、隔离检出和干净状态。
2. Catrice 并行分工，OpenCode 默认。打包负责独立临时构建和验收工具，性能负责基线、候选和隔离会话探针，文档负责按 .release 核验变更和说明草案。MA 负责远端执行、检查、Git 与产物交付。不得在仓库恢复 release.sh。
3. just release-docs-check、just bench-render-scale、指定 0070 基线的 scripts/release_perf_smoke.sh。显著变化复测 60 秒，记录 CPU 和 1/15 窗格对比。检查 0070 与 0071 两端组合。对构建来源与被测二进制核验 SHA-256。
4. 在干净源按确认平台构建，检查许可证和解包，Linux 原生、ARM 模拟、Wine 及 macOS 静态核验按现场条件记录。按顺序组装 Full 和清单，核对七包七摘要，隔离目录完成回收前核对交付。失败保留证据，只清理本任务临时路径。检查 git diff --check、Trellis 和发布说明，停止在审阅。
