# Herdr 0071 稳定版候选

从已完成人工验收的桌面主题、Settings、Linux helper 和终端增量颜色修复工作区准备稳定候选。用户确认 v0.9.5-sparkuru-patch-v0.7.1-0071，基线为 0070 的 8c763b6612fd6a0737e222fafff5fd5e65ea194b。

- R1 完整回归通过后，按已确认的 feat: unify desktop themes and settings and fix terminal redraw colors 提交本轮源码、配置文档和八项归档及对应规范、索引、日志。排除本任务与本地工具，记录完整 SHA。
- R2 在 lab-aio 隔离干净提交上验证发布文档、Release 渲染规模、与 0070 隐藏及可见输出性能对比、版本互通和升级边界。调查异常并列明未覆盖项。
- R3 Linux 和 macOS 双架构 tar.gz，Windows x86_64 ZIP 和 tar.gz，Full 离线包，共七包及七份同名校验。核对许可、架构、权限、ConPTY、版本、Full 内容、两端摘要以及每平台验证方式。
- R4 提交内部证据与附件清单供审阅，在 dist/0071-短提交 生成 release-notes.md，提供路径、摘要和正文。只准备候选，禁止推送、打标签、创建 GitHub 草稿、上传或更换安装。
