# 实施顺序

同一任务按以下顺序推进，每步依赖前一步的契约。用户审阅后才进入实施。

1. [ ] R1、R5。按跨运行时、协议和 UI 的高风险改动处理。实施前复核 src/client/mod.rs、src/client/endpoint、src/server/headless 的消息路径及帧限制，记录基线并进行架构评审。保护 endpoint 兼容夹具、terminal_host、workspace_state_key、file_preview 和本地插件交互。先验证旧服务和无插件导航。
2. [ ] R1、R2。增加可选方法和协商覆盖，解耦基础活动栏。确认 --remote 即使使用 Local 标识也不会走本地读取。验证新旧两端交叉组合及不支持的方法。
3. [ ] R2、R4。实现远端 Rust 目录和文本读取、根限制、分页及取消，再接入目录树、固定和中央阅读器。验证同名文件、不同平台路径、越界链接、文件替换、特殊文件、大目录和截断。
4. [ ] R3、R4。增加独立 Git 和 rg 能力。验证工具缺失、非仓库、超时、快速切换和隐藏后的结果隔离。检查终端输入及断线清理。
5. [ ] R5。核对 docs/next 和架构契约，记录实测矩阵与回退点。任一步可撤回对应方法声明，保留基础连接。不得修改冻结夹具来消除兼容性失败。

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
