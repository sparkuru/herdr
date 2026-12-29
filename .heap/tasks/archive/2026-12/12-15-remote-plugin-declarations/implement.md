# 实施与验证

1. 保护 plugin_link_works_offline_and_is_global、plugin_link_list_unlink_cli_smoke_test、plugin_enable_disable_updates_registry_state、terminal_surface_changes_after_install_preview_abort_build、plugin_install_rejects_manifest_changed_by_build 和 machine_plugin_connection_errors_never_use_local_offline_state。确认已有插件和注册表缺字段可加载。
2. 接入可选清单结构与 InstalledPluginInfo，更新构造点。覆盖显式空声明、正常 API、未知方法和字段、缺失范围、非法输入、控制字符、构建后声明改变及清单不可用。项目主会话同步生成未发布 JSON schema 并检查冻结端点夹具。
3. 复用 CLI 信任预览及确认流程。在 link 和 enable 上添加 CLI 专用确认选项，保留路径首参数的原样解析、远程目标路由和既有 API 参数。验证取消、非交互拒绝、显式同意、禁用式链接、已安装与未声明插件，以及插件列表不执行插件。更新 docs/next 中英文插件说明。
4. 主会话在 lab-aio 隔离 Linux x86_64 工作区运行 just test-one plugin、相关 status 和共享模块适用的完整检查。使用隔离配置和带可观察标记的本地测试插件，核对拒绝未注册、确认后可启用、查询不产生执行标记、失败后的终端可用、旧端缺字段正常。记录实际主机、服务、测试结果和未测组合。核对 SSH 端无插件分发、额外安装或暂存，清理本次夹具。

## 2026-12-15 验收

在隔离配置中链接声明 pane.send_text 与 all 的插件，无交互确认时拒绝，--yes 后成功。status 和 plugin list 后执行标记不存在。插件套件覆盖旧清单、失败隔离、禁用及启用。声明不构成沙箱，不向 SSH 目标分发插件或写文件。
