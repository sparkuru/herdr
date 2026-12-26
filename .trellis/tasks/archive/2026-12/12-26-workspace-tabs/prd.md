# Workspace 内部 Search 导航

工作方向三：Workspace 导航重构

## 6.1 合并 Search

将当前左侧一级导航中的独立 SEARCH 合并到 WORKSPACE。

一级导航保留：

```text
HERDR
WORKSPACE
...
```

Workspace 内部页签顺序固定为：

```text
Files    Search    Git
```

非 Git 目录：

```text
Files    Search
```

Search 始终位于 Files 与 Git 之间，避免 Git 能力变化导致 Search 位置变化。

布局参考：

```text
┌──────────┬─────────────────────────────────┐
│          │ Files     Search     Git    ↻   │
│  HERDR   ├─────────────────────────────────┤
│          │ 42-herdr                        │
│          │   ▸ .cargo                      │
│          │   ▾ src                         │
│ WORKSPACE│     ▸ client                    │
│          │       main.rs                   │
│          │                                 │
│          ├─────────────────────────────────┤
│          │           Transfers             │
│   ...    │                                 │
└──────────┴─────────────────────────────────┘
```

功能要求：

- 移除独立 SEARCH 一级按钮及其对应布局占用。
- 保留现有 Workspace 的 Pin、Refresh、目录菜单等功能。
- 保留已有 Search 快捷键，并将其路由到 Workspace 的 Search 页签。
- 保留已有搜索能力、大小写、全词、正则等适用选项。
- 搜索结果点击后在中央阅读器打开文件并定位匹配位置。
- Files、Search、Git 各自保留适用状态、查询内容、滚动位置及焦点。
- 切换 Search 或 Git 时，不清空 Files 勾选或后台传输。
- Transfers 继续归属 Files。
- 保留 HERDR 与 WORKSPACE 同时打开的能力。
- 非 Git 目录隐藏 Git，重新进入 Git 目录后恢复。
- 不支持某项远程能力时合理降级，不能显示虚假的可用操作。
- 保留本地插件与远程原生能力的边界。
- 适配窄窗口、不同主题、透明背景及现有鼠标交互语言。

原 `native-uiux.md` 中独立 SEARCH 入口的要求已由本次明确需求更新，应同步调整有关规范、实现和测试。
