# 预览验收

hdrfix29-edit 负责终端链接原文、授权和保存，endpoint 对接可选能力，map 负责缩略图和 Notice，docs 更新三语草稿。MA 核对协议、路径与版本检查、旧端和错误处理。只在具备文件编辑与链接编辑能力时请求绑定预览。预览 ticket 绑定路径和来源，显式编辑重新校验原窗格、链接与路径，独立授权写入，丢失提交结果不重放。获取编辑授权后的终端链接留在阅读器，不能移至 Panel。已有预览能力但缺编辑能力时说明原因。完全不支持链接预览的旧端保留原绝对链接处理路径。缩略图按视觉行和颜色采样，每桶最多四行。大型 Markdown 的复杂上下文超出采样范围时保留源码轮廓。

hack4fun Linux x86_64。first 在并行实现期间检出两处可见性/类型问题及 Panel 意图分支遗漏。second 546/548，权限错误解释和旧端提示去重失败，另有两项 Clippy。assets 文档 7/7、UI 热路径 6/6、集成资产 56/56，性能检查因中间版本缺 ticket 未编译。third 188/189，余权限错误，Clippy 通过，阅读器 profile 搜索标记失败。修复已知只读原因分流、Notice 去重和缩略图搜索标记后 fourth 162/162、全目标 Clippy -D warnings 和 workbench_reader_profile 通过。120×36 调试构建，约 8 KiB、64 KiB、2 MiB 文档缩略图拖动平均约 10.6、10.7、10.6 ms，仅为隔离调试观测。日志 .local/hdrfix29-*.log。未代替用户实际操作 SSH 和桌面。

最终 preview 批次联合回归 261/261。ready 批次命中裁切调整后 73/73，cargo fmt --all -- --check、全目标 Clippy -D warnings 和调试构建通过。ctrl_hover_render_scale_profile 激活时 1/15 窗格中位 1196/1200 微秒，未单独测笔记拖动。分批定向回归，未运行全套。构建输入摘要 e9fe98c8a87e06a925935a26866f35db0fd8a90c0e7d21ce4dce7e8978a9f32c 与本地一致。取回核对 SHA256 00c4b574c33fffee6691c54ccd97ec5e78ab96b43a4de17badef0c3f266220e1 后只切换 .local/preview/herdr。七个 /tmp 快照均已清理，HOME 下无 herdr-build.*。
本地 apne3-ops-bastion-04 默认旧预览 0.9.5 在运行，独立 preview-1229-fix 未运行，能力未知。lab-aio 实为 hack4fun，0071 在运行，旧端没有新链接编辑授权。两端均有文件、预览、Git、搜索，repo 和 plain 样例已核对。未重启、交接、改安装或操作真实集成配置。人工步骤 .local/hdrfix29-manual.md。
