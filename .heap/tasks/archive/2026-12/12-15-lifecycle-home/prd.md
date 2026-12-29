# 统一 HERDR_HOME 与安装归属

[父任务](../12-15-herdr-lifecycle/prd.md) · 阶段 1 · 前置阶段 无

## 交付范围

本机和 SSH 登录用户各自解析环境。显式 HERDR_HOME 优先，未设置时新安装使用 ~/.herdr/，Windows 使用 %USERPROFILE%\.herdr，明确识别为旧 Fork 时兼容原路径。区分程序、平台包、配置、会话、插件、状态、缓存、日志与运行文件。记录 Fork 管理的文件及版本。

## 验收

- [ ] 显式目录、旧 XDG、Windows 已有 standalone、长 socket 路径、只读目录和不同用户分别验证。
- [ ] 已运行服务保持可达，路径冲突不覆盖。
- [ ] 全新用户、原生共存、旧 Fork 和显式覆盖分别验证目录选择。

## 对照位置

src/config/io.rs、src/session.rs、distribution/install.ps1

## Master 验收记录

OpenCode `ses_d735b60dbffez8nG6slggwh8DN` 实现，Master 审查并在 lab-aio（hack4fun）的隔离工作区验证。实现提交 `5af1e7e8`，变更范围见该提交。

Linux x86_64 的 just ci 通过，4,379 项通过，18 项跳过。just docs-contract-test 通过。首次并行运行受容器 PID 上限影响，调整至 4096 后修复调试版独立 XDG_STATE_HOME 回归。默认与命名旧 socket、独立根、只读查询、长路径、归属记录和用户目录样例均通过。Windows standalone 仅核对目录样例和代码，未在 Windows 执行。
