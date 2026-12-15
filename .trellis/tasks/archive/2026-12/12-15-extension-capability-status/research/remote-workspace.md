# 本地与远程工作区能力对齐（讨论稿）

录屏 simplescreenrecorder-2026-12-15_10.04.20.mkv 约 3 秒已打开 Files，约 7–10 秒可见简化搜索栏和 No matches。未捕获无偏好的首次连接，不能据此认定查询结果有误。

- e4d85317 的工具栏调整涉及 examples/plugins/files/browser.py、files.py 和客户端外壳。src/client/remote_browser.rs 的 draw 单独绘制 Files · Git [g] 和底栏。先以本地操作为验收基线，统一控件与交互，避免引入远程插件进程。
- src/client/file_connection.rs 在面板隐藏时跳过查询。RemoteBrowser::next_query 也要求可见，reconcile 又依赖 Tools 结果开启搜索。将搜索能力确认与目录枚举分离。连接时只确认一次，复用可靠的握手证据，必要时独立异步探测。隐藏时不扫描文件、不轮询目录。断线丢弃旧代次，重连重新确认。
- examples/plugins/files/search_worker.py 支持大小写、全词、正则，src/remote_files.rs 固定忽略大小写并按字面匹配。先对齐 rg 的选项、结果分组、行号和预览定位。新选项需要单独协商，旧端只展示真实支持的选项。

建议按文件所在机器选择处理方式。目录和文本始终保留原生能力。搜索首选可运行的 rg。缺少时评估内置 Rust 限额字面搜索与 Python 标准库方案的成本、忽略规则和取消行为。Python 存在本身不能证明可搜索。不得把远端内容拉回本地扫描，不自动安装依赖。无可用实现时隐藏搜索并在 status 说明。状态查询与界面复用同一能力判定，区分可用、受限、未知、不可用。

验收覆盖空偏好首次连接、恢复连接、旧端、无 rg、有无 Python、不可执行工具、隐藏和切目录时取消。用两端同一份样例对比大小写、全词、正则、忽略文件、空结果和打开匹配行。此稿不改变已确认的首版外部插件范围。
