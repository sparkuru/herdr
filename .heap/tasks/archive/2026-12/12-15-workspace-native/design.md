# 两条工作线的边界

[原始录屏与源码调查](../12-15-extension-capability-status/research/remote-workspace.md)记录当前差异。已选内置 Rust 路线。Python 保留给已有插件，内置搜索不依赖 Python。沿用 SSHX 评估（本地研究 `12-15-remote-minimal-footprint/design.md`）的最小安装约束。

客户端负责布局、交互、选择和显示。文件所在端负责目录、读取、Git 与搜索。服务报告事实，客户端按连接能力与呈现环境推导可用操作。status 与 UI 共享判定规则，不能假设离线 CLI 知道活动目录或终端的全部事实。基础视图不执行外部插件。新协议能力逐项协商，保留旧编解码与只读浏览边界。

| remote-workflow 子任务 | 分工与依赖 |
|---|---|
| paths、download、upload | Workspace 提供选择、端点、目录及原目标上下文。远程任务实现路径操作、完整传输和确认。先约定动作接口，避免绑定即将迁移的绘制代码。 |
| paste、transfers | 远程任务拥有暂存、投递、进度与取消。Kitty 只处理本地显示；上传成功不能证明可预览。 |
| ports、workgroup、actions | 远程任务拥有转发、恢复、命令与授权。恢复时重新确认能力，不复用旧连接的根令牌。 |
| plugin-declarations | 消费 status 的扩展模型，负责外部声明及权限提示。首版 status 仅接入内置 Workspace。 |
| ssh-only-study | 仅研究，维持无法运行兼容 Herdr 时连接失败的约定。 |

路径与传输可在界面迁移前交付，迁移时必须保留已交付操作。预览长度限制不得用于完整下载。远程图片传输不在本轮范围。
