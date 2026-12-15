# 扩展能力树与运行环境诊断

让用户通过 herdr status 和 herdr --remote lab-aio status 看清当前可用的功能及限制来源。优先于 Kitty 图片兼容性任务规划。

## 文本输出草案

以下展示一种缺少 Git 的环境，实际输出取决于可验证的能力。

```text
extensions
└── workspace/
    ├── ✓ files
    ├── preview/
    │   ├── ✓ plain_text
    │   ├── ? highlight   capability unknown
    │   └── ✗ image       remote image transfer unsupported
    ├── ✗ git             requires git
    └── ✓ search
```

## 验收条件

- [x] 本地和远程完整状态使用同一棵树替换文本 workspace_files 区块，保留其他区块。正常项只显示符号和名称。异常项附简短原因。
- [x] 绿色 ✓ 可用，红色 ✗ 不可用，黄色 ? 未知，灰色 − 明确禁用。非交互输出无 ANSI，保留符号。JSON 无颜色或绘图字符。
- [x] 分清远端工具、传输和客户端限制。旧服务未报告、服务停止或终端能力未知时指出原因。不得从 preview 一个布尔值推断高亮或图片可用。
- [x] 保留 --json 的 server.capabilities.workspace_files 及既有退出语义。新增结构化能力数据须向后兼容。查询保持只读，不启动服务、安装依赖或执行插件。
- [x] 覆盖缺 Git、缺 rg、旧服务、服务停止、非交互输出及本地和 SSH 场景。记录原生 CLI 验收命令及实测范围。

## 已确认范围（方案 A）

建立统一的扩展能力模型，首版只接入内置 workspace。为外部插件预留同级节点和数据提供接口，不展示占位节点，不读取外部能力声明，不增加插件执行、配置或协议。图片协议探测和新增预览功能另行处理。

## 与后续任务衔接

归属[内置 Workspace](../12-15-workspace-native/prd.md)。状态与 UI 共享能力规则，允许表达部分可用及受限原因。实际降级引擎由 [fallback](../12-15-workspace-capability-fallback/prd.md) 提供，接入前不得宣称可用。外部插件声明归 [remote-plugin-declarations](../12-15-remote-plugin-declarations/prd.md)。
