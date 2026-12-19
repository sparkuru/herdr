# 终端文件链接验收

在 lab-aio（hack4fun）隔离工作区 ~/preview-dev.StHPkR，基于 a59e1735 加本轮未提交改动构建 Linux amd64。debug 程序与 SSH 实验室副本 SHA-256 均为 b729258b9059aab32f6ddd496deb45731027798b6566849d6cec88e5602d0c03。

- just lint 通过。补充输入与能力回退测试并格式化后 just test 4432 通过，18 跳过。维护、UI 热路径、集成资产和文档契约通过。
- 独立 tmux 会话关闭侧栏时，Ctrl 点击绝对路径 :2:4、带 %20 的 file URI #L2 和 OSC 8 标签均显示预期第二行。Esc 后回到 shell 并成功执行算术输出。首次测试程序的点击辅助函数参数错误，修正后完整通过。
- SSH 独立容器客户端和服务端在 /tmp/remote-link.rs 写入不同内容。Ctrl 点击 file URI 显示服务端第二行，未出现客户端文本。Esc 后可输入并重连。设备已回收。记录位于 /opt/herdr-workspace/lab/run-rp1PoMc6/full-6c67a9afeb09/probe-20261219-224424。
- 通过测试检查插件优先、缺少能力回放、目标变更拒绝、符号链接拒绝及 Unicode 定位。未在具体 Agent、Windows 或 macOS 实机验证。普通终端文本按空白分词，含空格的路径使用百分号编码的 file URI。图片沿用本地图形能力，未在图形终端实测此次链接入口。未更新安装。
