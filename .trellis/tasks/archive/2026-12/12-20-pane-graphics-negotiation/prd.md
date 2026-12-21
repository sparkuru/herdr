# 修复 Herdr 面板图片能力误报导致的缩略图留白

## 目标与影响

让面板内应用在启动时获得可信的 Kitty Graphics 探测结果。图片无法显示时，Codex 应只显示附件标记。问题影响输入区可用高度，附件仍能发送和识别，优先级 P3。

## 现场记录

2026-12-20，Windows x86_64 Herdr 0044 经 SSH 连接 Linux 默认会话。远端已安装 0044，服务仍为 0043，协议 22、端点第 1 代兼容。Codex 0.178 和 0.179 粘贴图片后均在 `[Image #1]` 上方留下约四行空白。右上角的路径入队提示只说明图片已暂存。原始会话为 `01a28f1e-ad53-7a52-aca4-6d1fe91dd49f`。

Linux 服务于 12 月 19 日 14:29:52 启动，迁移后的配置文件于 14:30:14 创建，内容为 `terminal.kitty_graphics = false`。0043 新面板仍对查询 31 返回 OK。热交接到 0044 后，新面板仅返回设备属性，用户重连后确认留白消失。版本、进程和配置加载时机一起改变，不能据此认定是版本回归或迁移代码缺陷。

## 最小复现

1. 在隔离 Linux 测试账号准备 Herdr 0044、Kitty 和 Codex 0.179，准备一张小 PNG。打开两个独立终端，使用相同的临时命名会话。先确认该名字未被占用。
2. 终端 A 启动服务，终端 B 在 Kitty 中连接。以下分别为两个终端的命令，环境变量只对此次进程生效。

```sh
printf 'onboarding = false\nterminal.kitty_graphics = true\n' > server.toml
HERDR_CONFIG_PATH="$PWD/server.toml" herdr --session graphics-repro server
```

```sh
printf 'onboarding = false\nterminal.kitty_graphics = false\n' > client.toml
HERDR_CONFIG_PATH="$PWD/client.toml" herdr --session graphics-repro
```

3. 在新面板启动 Codex，粘贴 PNG 的绝对路径，等附件标记出现，无需发送。观察标记上方是否预留三行缩略图和一行间距。用完后退出测试应用并执行 `herdr session stop graphics-repro`。每组均重新启动服务与应用。
4. 对照结果见下表。历史实测使用 Xvfb、Kitty 和真实 Codex，先在后台面板启动应用再连接客户端。复测应分别覆盖先连接和后连接，避免将两种时序混为一谈。

| 已测环境 | 结果 |
| --- | --- |
| Kitty 直接运行 Codex | 显示缩略图 |
| Herdr 服务端关、客户端关 | 仅附件标记，无留白 |
| Herdr 服务端开、客户端关 | 仅有空白占位，查询返回 OK |

## 需求与验收

- [x] R1 服务端显式关闭时，新建和恢复面板均不确认支持图片。迁移后旧进程配置未生效时有可操作提示，或从启动顺序上避免失配。
- [x] R2 单个不支持图形的客户端连接时，新启动的应用不收到虚假 OK。Windows 经 SSH 重测无空白，附件路径和发送保持可用。
- [x] R3 双端开启且实际支持传输和绘制时，Kitty 正常显示缩略图。覆盖无客户端、混合客户端、重连及热交接，记录已经缓存结果的应用边界。
- [x] R4 旧端点仍可连接，配置和会话不被覆盖，不修改 Workspace 文件预览语义，不引入 Codex 专用分支。

技术方案见 [design.md](design.md)，执行顺序见 [implement.md](implement.md)。
