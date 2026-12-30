# 全局菜单与 PORTS 表单验收

2026-12-30。用户确认五项菜单、停服确认及 PORTS 栏内字段和预览。catrice menu40 使用当前默认 Codex gpt-6.1-terra max。menu 负责客户端和确认，server 负责可选 endpoint 请求与保护，form 负责悬停和字段，docs 负责三语，lab 负责隔离终端，check 负责独立审查。MA 复核并在 lab-aio 的 Linux x86_64 构建、验证。
- 关停要求当前目标主动声明 server.stop.v1。原 CLI server.stop 语义及冻结方法基准不变。确认时捕获主机、会话、连接代次与启动标识，目标不明确或变化则拒绝，忙碌时不排队。拒绝自定义 socket 冒用 default。普通 detach 不受影响。
- PORTS 顶部三控件独立高亮，离开及失焦恢复。栏内依序 SSH host、Remote port、Local port，显示本机访问地址到目标服务的方向，区分 SSH URI 端口。保留空 Local 跟随和已有编辑语义。
- 证据 .local/menu40-*.log。suite1 在测试文件尚未生成时中止。suite2 5240 通过、1 失败、23 跳过，唯一失败为生成的 API 文档。schema 按仓库生成流程远端生成，仅新增 server.stop.v1 空参数分支。文档 7/7。final1 正常模式含该项定向 870/870、架构 6/6。补充连接路径核验后 final2 147/147，最终 final3 6/6 含 19 种身份组合，格式、Clippy 全目标 -D warnings、构建通过。未声称最终全量全绿。
- 容器 pty0 未生成第二会话数据目录，pty1 修正后通过。pty-final 使用最终二进制及 140x36 原生 PTY，真实 Shell、标题悬停、单分隔、按键顺序、地址预览、本地监听、重开、五项菜单和默认取消均通过。明确确认仅停止 m40，m40peer 与同一监听存活。删除隔离规则后监听释放，管理器退出。未对用户服务执行关停，未实际远程关停。远端八个临时源码目录已核实不存在。
- HEAD 16ca5b84 加工作树。src 清单摘要 4f47e061511656bef4245354917f366fbcc98d54cd0b7eda4cbc67fa2a1471bb，预览 SHA256 ddad1b9a895d3d0a76f0d6a17324f317bda7c90aa7db7b06d5f0bdb73b475a46。原子更新 .local/preview/herdr，保留旧构建。本机 apne3-ops-bastion-04 默认预览服务 0.9.5 运行，支持 preflight/mixed。hack4fun 默认服务 0071 运行，不支持这两项。两端安装 0071，协议 22，generation 1。Files、文本高亮、Git、搜索、彩色缩略图可用，Kitty 未确认。repo 与 plain 保留。实际视觉验收由用户进行。

## ports41 · 2026-12-30
用户确认以 Settings 风格居中弹窗替换新增和编辑的栏内表单。catrice Codex gpt-6.1-terra max，ui 两轮实现及单测，tests 集成，lab 隔离 PTY，docs 三语，check 独立审查。MA 复核、远端验证并验收五项。无协议及服务改动。
- lab-aio Linux x86_64，证据 .local/ports41-*.log。checks1 64/66，修正 URI 服务端口折行及紧凑侧栏命中。修复空箭头、过多空白、同批提交使用过期布局和短屏身份错误不可见。final1 桌面 824/826，已覆盖前两项，余下两项为并行快照中旧提示断言。最终同步断言，调整极窄窗口标签及保护，final2 PORTS 72/72，格式、构建、全目标 Clippy -D warnings 通过。架构 6/6，文档 7/7。未跑最终全量。
- pty-final 140x36 原生终端，居中 72x19，Advanced 72x21，未填与预填焦点、实时地址、错误时草稿、新增监听与编辑、取消及清理通过。断网容器仅验证本机监听，本轮未测 SSH 数据转发。四个临时源码目录核实已清理。人工视觉待用户体验。
- 16ca5b84 工作树，远端格式化后 src 清单与本地 e78a4b53ca7ec0b40d38999b0fbc3f41ee5f66143e2e28228e7f98fb745c940d 一致，预览 658e921865df611dbd8edb85edc83525eb590e8e6c89260a8e4c3ce5eb864f5a 与 PTY 实测一致，原子切换。apne3-ops-bastion-04 服务 0.9.5、hack4fun 服务 0071 运行，协议 22 / generation 1，本机支持 preflight/mixed，远端不支持。两个安装均为 0071 未动。两边 Git 样例保留，本机 plain 原链接指向目录缺失，原址新建并补 README.md、RemoteDemo-1229.md、notes.txt，两端 plain 均非仓库。

## finish43 · 2026-12-30

- PORTS 新增与编辑弹窗的三组字段之间各留一行，说明内缩两格。高度不足按顺序收紧空行和提示。catrice spacing 2，MA 验收。first43 92/92 含 PORTS，suite43 5259 通过、23 跳过。最终 portsFinal 原生 PTY 验证 72x19、展开 72x21，预填、草稿、监听和清理通过，未复测 SSH 数据通道。视觉留给用户。
- 预览 05a315b57e01b45229137e77ed22f48ae8f805b3f2d1693603b021d03228c0d7 已核验并原子切换，构建及日志详见 12-30-codex-background-completion/verification.md。apne3-ops-bastion-04 正式服务 0071、开发服务 0.9.5 均运行，hack4fun 0071 运行。预览连接两端协议 22、generation 1，本地开发服务支持 preflight/mixed，远端不支持。两端样例状态保留。

## ports44
16ca5b84 工作树，lab-aio Linux amd64。修正格式及旧标签高亮断言后，.local/ports44c.log 格式、254/254、构建通过。两份 Rust 文件与预览 SHA256 核对一致，已切换 f379d84fbca3cffa48a094c7dc237036bba66c47ccfc60e6ea7b0cdb13fcac1e。apne3-ops-bastion-04 开发服务 0.9.5、hack4fun 0071 运行，文件能力正常。未实测桌面或新建转发。

2026-12-30 用户确认 PORTS 表单改版（预览 f379d84f）验收通过。
