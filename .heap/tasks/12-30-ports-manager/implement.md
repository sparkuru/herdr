# 实施与验收顺序

高风险边界包括跨进程所有权、持久化和桌面输入投影。启动前复核 Heap 绑定、规划审批、工作区差异及父任务基线。MA 按 catrice 当前默认配置派工，工作者不编译、不操作服务、不越界改动，MA 统一集成和独立远端验收。

1. [ ] 先固定 P1–P3 本机消息、身份和租约接口。保留 port_forward_binds_loopback_and_drop_releases_only_its_listener、initial_surface_size_uses_persisted_endpoint_chrome 及父任务 51 项布局回归。评审异常退出、同端口竞争和存储失败。
2. [ ] 接口确定后并行分工。后端负责本地管理器、平台及持久化。转发作业负责 src/remote/ports.rs、SSH 启动上下文和 CLI。视图作业负责列表、表单、菜单与计数。布局作业负责 shell 几何、状态、命中及焦点。入口和共享文件指定唯一集成人。Panel 由原任务负责 file_preview/view.rs，单独验收。
3. [ ] 联调 P1–P7。验证首次并发启动、私有 socket、过期请求、同名不同身份、CLI 异常退出、断线重连、规则文件损坏、配额、管理器换代及多窗口计数。隔离 lab 通过真实回环 sshd 核对字节往返和连接数，覆盖无客户端、Session 退出及交接前后持续传输。仅使用隔离实例，不重启用户服务或系统，冷启动模拟须明确标注。
4. [ ] 更新 docs/next 英中日草稿及相关共享规范，区分初版、常驻和临时语义。MA 检查兼容性、错误脱敏、无插件布局与 1/15 窗格开销。按共享模块影响决定全套，已通过项无新风险不重复。
5. [ ] 仅在通过验收后准备隔离预览，核对来源、摘要、两端版本、服务与能力。原生 CLI 交给用户实际体验。异常时保留现有预览，停止仅本次创建的隔离实例，保留用户规则及未提交内容。记录实测与限制，不提交、不归档、不部署。

## 远端命令
仅 MA 逐条使用此前缀，默认并发，按需沿用远端缓存的 dev/test debug=0 设置。

`HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun HAKO_REMOTE_MEMORY=9g ./hako remote`

- `just test-one ports`、`just test-one client::shell`，按实际测试名称补齐跨进程与 IPC，避免重复覆盖。
- `cargo fmt --all -- --check`、`cargo clippy --all-targets -- -D warnings`、`cargo build --locked`。
- 共享模块变化时 `just hako-test`，扩大布局或渲染工作时 `just bench-render-scale`。核对架构及文档检查，单独报告 CoW 等环境限制。

## ports39 执行
用户已确认截图修正。并行处理 P8 存储、P9/P10 UI、独立容器样例与 docs/next。MA 核对与 ports38 差异，按上方远端约定跑受影响范围、格式、Clippy、架构、文档及真实 SSH，核对摘要后切换独立预览。无用户配置、服务、安装变更。
