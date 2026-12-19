# 普通版与 Full 全平台资源包

[父任务](../../../12-15-herdr-lifecycle/prd.md) · 阶段 3 · 前置阶段 无

## 交付范围

保留单平台发行物，增加带版本的 -full 归档，复用相同程序和安装资源。清单包含完整 Fork 版本、平台、架构、文件、大小和 SHA-256，随包提供许可材料。

## 验收

- [x] 覆盖 Linux 和 macOS 的 x86_64、aarch64 以及 Windows x64 完整 ZIP 含 ConPTY。
- [x] 逐项校验与单平台产物一致。
- [x] 缺件、错架构或损坏明确失败。
- [x] 普通版与 Full 解包后分别检查安装根，不能覆盖原生入口。

## 对照位置

docs/fork-release.md、scripts/release_licenses.py、scripts/release_macos.py

## 验收记录

实现提交 `bf48dee6`。OpenCode 会话 `ses_d737fa71fffeXYGOHKRJzbCkPW` 在调研后中止，无代码改动。`ses_d73798269ffebbMXWS2hNetFjt` 负责 scripts/release_full.py、scripts/test_release_full.py 和 docs/fork-release.md。无前置依赖。Master 复审并在 lab-aio（hack4fun，Python 3.13.5）隔离目录执行以下检查。

- `python3 -m unittest -v scripts.test_release_full` 4 项通过。五个合成单包逐字节比对、独立目录解包及原生入口保留、CLI 组装和校验、架构与清单错误、缺件及损坏拒绝。首轮 DLL 样例标志错误和后续 gzip 截断漏检均退回原会话修复。缺失 ConPTY 测试已核对具体错误。
- `python3 -m unittest scripts.test_release_licenses scripts.test_release_macos scripts.test_package_windows_conpty` 32 项通过。暂存内容空白检查通过。
- 独立 Python 工具按项目范围执行针对性测试。未运行全量 just check，未构建或发布五平台真实产物，未在目标系统安装执行。包内摘要仅证明一致性，来源仍需独立核验。
