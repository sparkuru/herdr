# 实施顺序与验收

1. 先明确扩展状态、原因和能力来源，覆盖旧服务。与 remote-paths 核对选择及目标身份约定。独立的远程传输和端口工作无需等待整棵任务树完成。
2. 先修复首次连接的入口，再按 Files、Git、Search 逐项迁移。用现有 Python 插件作对照。每项保留回退，核对已交付远程动作后再切换默认入口。
3. 复用搜索界面接入无 rg 的原生降级。Kitty 采样可以独立进行，判定完成后接入预览能力。
4. 每个子任务实施前单独评审变更与验证范围。按仓库要求在 lab-aio 验证 Linux x86_64。用原生 CLI 对比本地和 lab-aio 的 repo、plain，分别覆盖无偏好首连、恢复、重连、旧服务与缺工具。记录终端版本、能力原因和未测组合。父任务验收不代替子任务验证。

## 2026-12-15 联合验收

本次开发只在 lab-aio（hack4fun）构建和测试，Local 表示该机的本地启动，SSH 表示该机隔离环境内 OpenSSH 到独立用户。遵从用户指示，不在开发者工作站运行图形或构建测试。Workspace 与 Remote Workflow 共享一次 Linux 验收。SSH 和 Local 均在无 Python、rg、git 时搜索 RemoteDemo 得到 5 个文件。普通目录可预览 notes.txt，旧服务仍可浏览，用户已启用的终端插件优先。Kitty 图形协议为验收基准。

- Linux x86_64，hako cargo build --release --locked --bin herdr。交付版本 0.9.5，协议 22，Endpoint 1，SHA-256 为 e3f5384559c6bdac48ea9c54b985693098ece35be6ee65f167e0af5cd9b7cd0f。原文件在两端各保留一份 herdr.prev-9wgfc2Mw。未重启日常服务。
- hako just lint、ci-tests 和 docs-contract-test。Rust 4339 通过、18 跳过。维护脚本 174 和 6 项，Bun 5、18、9、28 项，文档 7 项。Files 插件对照 19 项通过。最后将共享匹配器的 active_handle 获取移入输入线程以符合 Clippy 参数数量限制，重新验证 lint、graphics_probe 和 release 实际交互。
- bench-render-scale 的八组中七组通过。80×24、无图、retained=true 的中位数在 1 和 15 个窗格时分别为 10.996 和 70.561 微秒，增加 59.565 微秒。native_file_render_scale_profile 需要 CoW，当前 tmpfs 和 ext4 不提供所需的源文件保留，原断言失败。未改变该路径或放宽断言。未运行 Windows 跨平台检查。
- 图片和 SSH 交互证据位于开发者工作区 .local/preview/evidence-9wgfc2Mw。客户端文件版本不能证明当前运行的服务已具有新增方法。两台机器均保留旧服务。没有发布或推送。
