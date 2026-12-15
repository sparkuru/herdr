# 实施顺序

同一任务按以下顺序推进，每步依赖前一步的契约。用户审阅后才进入实施。

1. [x] R1、R5。按跨运行时、协议和 UI 的高风险改动处理。实施前复核 src/client/mod.rs、src/client/endpoint、src/server/headless 的消息路径及帧限制，记录基线并进行架构评审。保护 endpoint 兼容夹具、terminal_host、workspace_state_key、file_preview 和本地插件交互。先验证旧服务和无插件导航。
2. [x] R1、R2。增加可选方法和协商覆盖，解耦基础活动栏。确认 --remote 即使使用 Local 标识也不会走本地读取。验证新旧两端交叉组合及不支持的方法。
3. [x] R2、R4。实现远端 Rust 目录和文本读取、根限制、分页及取消，再接入目录树、固定和中央阅读器。验证同名文件、不同平台路径、越界链接、文件替换、特殊文件、大目录和截断。
4. [x] R3、R4。增加独立 Git 和 rg 能力。验证工具缺失、非仓库、超时、快速切换和隐藏后的结果隔离。检查终端输入及断线清理。
5. [x] R5。核对 docs/next 和架构契约，记录实测矩阵与回退点。任一步可撤回对应方法声明，保留基础连接。不得修改冻结夹具来消除兼容性失败。

## 实施阶段验证

先用 ssh -o BatchMode=yes -o ConnectTimeout=5 lab-aio true 检查远端，优先在隔离的 Linux x86_64 工作区验证。按改动选用以下命令，新增用例验证实际行为。

```sh
just test-one endpoint
just test-one terminal_host
just test-one workspace_state_key
just test-one file_preview
python3 -B -m unittest discover -s tests/file_plugin
git diff --check
```

共享模块变更后执行适用的 Linux 全量检查。扩大渲染或布局热路径时用 just bench-render-scale 对比 1 和至少 15 个 Pane。隔离会话实测 SSH 连接、无插件导航、三种工具组合、目录切换和慢响应时输入。Windows 客户端有可用环境时实测，否则明确记录未验证，不能用 Linux 结果代替。

## R6 状态命令

在第 2 步能力契约确定后接入本地和远程状态路由，第 4 步完成后核对能力信息与界面一致。覆盖参数白名单、会话选择、JSON 兼容、旧端、不可达、无程序、服务停止和正常运行。用模拟 SSH 命令记录验证未调用安装或启动路径，再在隔离会话对比查询前后的服务状态。运行 just test-one status，更新 CLI 帮助和 docs/next 的 CLI 参考。独立回退入口不影响默认连接。

## 2026-12-14 实施与验证记录

已完成原生只读文件通道、工作区概览、Git 和搜索独立探测、中央文本预览以及两种状态查询。实现沿用可选 endpoint control JSON 信封和握手能力列表，避免改变已发布的方法及 generation 1 编解码。目录观察只在面板可见且未固定时轮询，隐藏时取消请求。

- 自动审批拒绝将源码传送到 lab-aio，使用本地 Linux x86_64 hako。分开编译和测试，避免并发构建替换热交接进程的可执行文件。70 个窗格测试在默认进程限制和四路并发下失败。调整测试容器后，HAKO_PIDS_LIMIT=1024 HAKO_TEST_THREADS=2 ./hako just test 通过，4292 项 Rust 测试通过，18 项跳过。维护、UI 架构、集成和文档检查完成。
- 本地插件的 19 项 Python 回归通过。模拟 SSH 命令在隔离的 HOME 和命名会话中运行真实客户端、桥接与服务，验证服务停止及运行状态、目录跟随、固定与解除固定、Git 变更及文本预览。仅保留基础工具的 PATH 下，Git 和搜索显示不可用，目录和文本仍可用。
- 未实测跨主机 SSH、Windows、真实高延迟链路或非 Linux 路径替换行为。仍需在目标环境验收。未提交或归档。

## 补充验收

2026-12-14 用户授权后，使用 Linux x86_64 客户端和 lab-aio 上独立的同版调试程序通过真实 SSH 完成验收。临时启动脚本只为该连接选择测试程序路径和起始目录。首次状态查询显示服务未运行，连接后状态显示运行中，四项能力可用。用 PTY 验证打开 WORKSPACE、预览中文 README、依次切换三个目录后树内容更新、非仓库隐藏 Git 入口且保留搜索。切换时有时会出现两次加载提示。Windows 及高延迟链路仍未实测。

## 2026-12-15 补充验收

功能已随 ea8fbc26 提交。以上「未提交」是当时的进度。下列补测在 lab-aio 的隔离目录用 tmux、模拟 SSH 和实际 Herdr 客户端、桥接及服务完成。客户端使用 .local/workspace-review/herdr，旧端使用 12 月 14 日 herdr-preview 工作区的调试构建。未重新编译，未重复全量测试。测试会话、服务和目录已清理。

- R1 旧端返回 workspace_files=null。150×42 下打开 WORKSPACE 显示概览，没有文件操作，终端成功回显 OLD_OK。44×14 下保留 switch 和终端。
- R2 远端 PATH 无 Python、Git、rg。客户端和远端工作目录下分别放置内容为 LOCAL 和 REMOTE 的 probe.txt，中央阅读器只显示 REMOTE。跟随及固定见前次记录。
- R3 在 Git 仓库中分别只提供 Git、只提供 rg、两者都不提供，再分别放置无执行权限的 git 或 rg 并保留另一工具。状态 JSON 和面板入口一致，目录均可见。非仓库见前次真实 SSH 验收。
- R4 将 Git 替换为休眠 8 秒的测试程序。打开工作区约 0.2 秒后向终端发送 echo INPUT_OK，约 0.35 秒后已看到输出。探测超时后搜索和目录仍可用。已列出的文件撤销读取权限及移走后分别在面板内提示 Permission denied 和 No such file or directory。

## 2026-12-15 最终验收

用户确认按当前范围归档 R1–R6。R6 的 remote_status_is_read_only_and_uses_the_requested_session 覆盖未安装、服务停止、指定会话、运行中能力缺失及只读行为。旧服务实测返回 workspace_files=null。补测未逐项注入所有连接故障。

Windows 客户端连接 Linux、真实高延迟网络及隐藏或断线重连时的迟到响应未完成端到端验证。目录切换偶发重复加载提示，保留为已知现象。上述限制随任务归档。
