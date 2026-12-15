# 通过 herdr --remote 浏览远程工作区

## 目标

Herdr 是轻量、原生、开箱即用的 agentic 工作环境。让用户在跟进 Agent、回应提问时，能直接查看目标机器上的文件和变更，沿用本地工作区的操作习惯，无需 VSCodium 或额外脚本环境。

## 现状与部署边界

- src/remote/attach.rs 的 run_remote 已通过 SSH 探测系统和架构、查找程序并检查服务。沿用兼容程序、符合条件的同平台非 Windows 自身上传和显式 HERDR_REMOTE_BINARY，以及现有安装确认。src/remote/host.rs 的 remote-client-bridge 复用或启动服务。
- 用户确认沿用连接失败提示。如果无法运行合适的 Herdr，结束连接。不捆绑多平台程序、不下载同版本上游程序、不另建纯 SSH 浏览模式。
- src/client/mod.rs:494 禁用了远程 TerminalHostClient。活动栏依赖本地宿主。examples/plugins/files/herdr-plugin.toml 只声明 Linux/macOS 并启动 python3，scan.py 调 git，search_worker.py 调 rg。中央预览当前在客户端读文件。

## 要求与验收
勾选表示用户接受当前交付范围。平台和网络验证限制见 implement.md 的最终验收记录。

- [x] R1 已连接的兼容旧服务、无插件环境仍支持 HERDR、WORKSPACE 和终端。桌面布局允许时可直接切换两个基础面板，小尺寸保留紧凑导航。未声明的能力不出现可操作入口。
- [x] R2 无 Python、Git、rg 的远端可通过支持新能力的 Herdr 展开目录、跟随活动 Pane 的 cwd、按 Space 固定及解除固定、查看文本。同名本地文件内容不同，预览只显示远端内容。
- [x] R3 分别验证仓库内外、缺 Git、缺 rg 和工具不可执行。Git 状态和内容搜索各自按可用性启用，缺一不影响另一项和基本浏览。不自动安装工具。
- [x] R4 拒绝越界访问。无权限、文件消失、二进制、超大文件和超时给出局部提示。慢连接下输入可继续，切目录、隐藏、断线重连后不显示旧结果。列表和内容传输有上限。
- [x] R5 保留本地插件、现有端点兼容性及部署失败路径。覆盖 Linux 到 Linux、Windows 客户端到 Linux 的场景，区分实测和未验证组合。
- [x] R6 通过 `herdr status` 和 `herdr --remote SSH_REMOTE status` 查看目标环境、服务状态和文件能力，支持 --json。区分未安装、服务未运行、能力缺失、无法确认及连接失败，注明不可用原因。查询不进入 TUI，不安装、启动、停止或重启服务。远程查询绝不回落到本机。

## 范围外

远程编辑、同步、任意插件执行、远程图片传输和 Kitty 配置调整。图形能力未知或不可用时不提供相关操作。此次只扩展 --remote 的查看体验。
