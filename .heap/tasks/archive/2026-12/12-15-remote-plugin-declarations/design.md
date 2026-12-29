# 本地插件声明与信任提示

## 现状和边界

src/app/api/plugins/manifest.rs 读取 herdr-plugin.toml，src/api/schema/plugins.rs 的 InstalledPluginInfo 同时用于注册表与插件 API。src/persist/plugin_registry.rs 重新解析清单，失败时保留旧记录和 manifest unavailable 警告。src/cli/plugin.rs 的 install_github_plugin 在运行构建前打印预览并确认，构建后比较完整插件记录。link 支持在线和离线保存，enable 通过 API 修改注册表。命令展示由 CLI 负责，服务端继续持有注册表，不增加私有 TUI 控制。

只扩展本地安装、更新、链接、启用和插件列表。保留[能力树](../12-15-extension-capability-status/design.md)的状态含义，声明不是实测可用性。复用 Capability 的未知状态和理由区分未声明与未知方法，不把自报权限标成已经授权。status 不读取或执行插件，不改变全局扩展树。遵守[远程边界](../12-15-remote-workflow/design.md)，不向 SSH 主机分发文件，不把远程清单路径当成本机路径读取，不为插件增加远程操作。

## 清单与兼容性

可选清单声明如下。API 使用现有完整方法名，对照 Method::OPERATIONS 识别。工作区范围为 none、current 或 all。缺失表示未声明，显式空数组表示作者声明不调用 API。未知方法、未知范围或未知字段标明未知，避免将其推断为受限或安全。对输入数量、长度和显示字符施加边界，不输出控制字符或任意未知字段值。

```toml
[permissions]
api = ["workspace.list", "pane.send_text"]
workspace = "current"
```

InstalledPluginInfo.permissions 使用带默认值且缺省不序列化的可选结构。保留 JSON 方法名、参数、旧注册表及 generation 1 编解码。声明参与构建前后清单一致性检查。失效清单的缓存记录不可作为当前声明依据。单插件清单错误不得阻止其他插件使用或主终端运行。

## 提示和确认

- install 和 update 沿用现有预览、确认和 --yes。链接本地插件及启用前向 stderr 展示作者声明，保留 stdout API 响应。列表支持人读展示和原有 JSON。
- 本地启用式 link 或 enable 对声明 API、all、未知权限要求确认，非交互终端需传 CLI 专用 --yes。link --disabled 不启用插件。未声明的旧插件提示权限未知，保持原有调用兼容性。拒绝或缺少必要确认时，不修改注册表，不运行插件。
- 插件程序以当前系统用户身份运行，受操作系统权限与现有 Herdr 接口校验约束。声明不会限制文件读写、网络访问或可调用的方法，也不会授予新权限。本次确认仅用于 CLI 的风险提示，不改变直接 API 调用和已运行进程。
- 回退可撤下本地预览逻辑，保留现有插件及注册表。旧端缺少声明时显示未知，不自动安装或升级任何程序。
