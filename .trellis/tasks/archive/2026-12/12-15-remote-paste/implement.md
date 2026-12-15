# 实施与验收

1. 核对 src/protocol/files.rs、src/server/headless/files.rs 和 src/client/file_connection.rs 的目标及取消边界，保护 remote_workspace 与现有代际兼容测试。先覆盖状态机的拒绝路径。
2. 独立实现上述设计的数据处理，使用受限工作线程，接入按能力显示的客户端动作与清理。核对输入队列拒绝、暂存失败、过期、断开、同名重建、回执延迟以及一次上传后手动重插。
3. 在 lab-aio 运行 Linux 定向测试及共享模块检查，对照旧服务、真实 SSH、repo 和 plain，核对终端并发输入、操作前后文件与退出清理。记录实际证据后再验收。回退时关闭新增能力，保留用户数据。

## 2026-12-15 验收

真实 SSH 拖入 AAA.png 显示 Image staged 和 path queued。手动重插后暂存仍为一个文件，断开后为零。failed_writes_and_disconnected_workers_remove_their_files、replacement_cannot_be_recovered_or_removed_by_the_previous_owner 和 only_original_live_runtime_can_accept_a_staged_path 覆盖失败、24 小时失效、同名替换与拒收。旧端无回执时未知。只使用原临时目录，无额外程序，后台保留需显式上传。
