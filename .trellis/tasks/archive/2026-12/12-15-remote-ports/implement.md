# 端口实施与验证

1. 在 `src/main.rs` 的直接 SSH 分支中增加独立 ports 分派，在 `src/remote/args.rs` 拒绝同时指定 handoff 或远端快捷键。复用目标解析、status 及命令退出约定。错误参数和帮助不得连接。保护 `remote_status_is_read_only_and_uses_the_requested_session` 与 `extract_remote_args`。
2. 在 `src/remote/ports.rs` 实现进程内端口映射、监听和转发子进程生命周期。由 `src/remote.rs` 注册模块，平台层 `src/platform/unix_common.rs` 与 `src/platform/mod.rs` 提供 socket 到 stdio 的窄接口。显式 open 才允许打开本机回环 HTTP 地址。更新 docs/next 中英文远程说明。
3. 覆盖端口零值、溢出、主机/地址注入、重复映射、冲突保留原监听、关闭和 Drop 重新绑定、错误和终止释放，验证命令按参数传递、别名保留、浏览器只接受受管端口。主会话在 lab-aio 执行 `just test-one remote_ports` 及共享变更所需的 Linux 全面检查，保留冻结协议夹具。
4. 真实 SSH 验收使用隔离的远端回环 HTTP 服务和本机空闲端口。比较实际页面，验证 list、手动 open、close、重复绑定、已占用端口、目标不可达、SSH 子进程断开、Ctrl+C 和 EOF。核对原有 SSH 会话和用户转发仍可用。记录前后版本、status、目标机新增文件与旧服务情况。清理本次测试服务及目录。

## 2026-12-15 验收

隔离 OpenSSH 将 127.0.0.1 的 18480 转到 18481，HTTP 返回目标 README，关闭后释放。remote_ports_release_owned_listeners_only 与 remote_ports_failed_child_releases_the_forward 覆盖冲突、退出和 SSH 子进程失败。只用本机监听、现有 SSH 和只读兼容性检查，无目标脚本或配置。未启动桌面浏览器。
