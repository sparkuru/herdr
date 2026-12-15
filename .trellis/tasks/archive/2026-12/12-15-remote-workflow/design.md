# 边界与近期任务核对

- 12-15-remote-minimal-footprint 仅负责评估。沿用其 技术取舍（本地研究 `12-15-remote-minimal-footprint/design.md`），不重复创建研究工作。
- 12-15-extension-capability-status 负责只读状态树、原因与 JSON 兼容。新功能仅提供实际可验证的能力，外部声明留到 P2，不在首版状态查询中加载。
- 12-15-kitty-graphics-compatibility 负责本地显示探测。图片路径发送、普通文件下载均不代表支持远端图片预览。
- 归档 12-14-remote-workspace-files 负责浏览、预览、Git、搜索与状态。保留只读方法与 64 KiB 预览限制，另行协商传输能力。禁止静默切换纯 SSH。
- 归档 12-14-workspace-files-git-toolbar 和 12-09-docked-plugin-workspace 的本地工具栏、固定行为和插件宿主继续保留。新增操作避免占用已定义按键。
- 归档 12-08-fork-release-no-self-update 的安装来源和更新禁令继续有效。Unix 优先单程序，Windows 保留必要 ConPTY。

## 共用契约

服务端拥有传输事实，客户端拥有面板和选择。新功能按运行中服务协商，冻结 generation 1。异步操作绑定端点、服务实例、原工作区及目标运行实例，按操作 ID 核对结果。预览通路不承载通用下载。数据分块并施加背压，传输失败不得中断终端。详见原评估。

## 与内置 Workspace 的交接

参见[两条工作线的边界](../12-15-workspace-native/design.md)。Files 选择和展示由共享 Rust 视图承接，路径、传输和目标确认归本任务。迁移期间保留已交付操作及用户显式配置。外部插件声明沿用已有 P2 任务。双向传输无需等待 Kitty 预览验收。
