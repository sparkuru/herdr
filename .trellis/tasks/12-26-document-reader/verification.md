
## 2026-12-26 Linux 隔离模块验证

hack4fun，herdr-build.3Yt4d2GK，导航快照加阅读器、Stage、平台监听及保存模块。测试编译曾收到 SIGKILL，关闭增量和调试符号后 nextest 18a98d91-f4df-45c6-b094-7ff8155c0b6f，workspace_files、file_preview、highlight、preview_ 过滤共 97/97 通过。此处未接入完整 UI 与联网协议。

## 集成
参见 [SSH 交互](../12-26-workspace-workbench/verification.md#ssh-交互) 的实际设备、构建、终端帧及用例记录。Linux 4de8345a 验收通过，后续改动另记。

## 2026-12-26 阅读器截图反馈

多行选区包含空行的正文使用浅底，准确选中文字仍反显，当前行保留原色。标题按显示列居中，空间不足先保留按钮和路径尾部。按钮底色、间距、点击区域共用一套布局。模式和保存状态间隔随可用空间缩短，长错误仍能占用标题。路径来自端点根目录和相对键，草稿、保存与语法识别继续使用原键。

hack4fun，953c60c5 加工作区改动，herdr-build.VlZpVbnt，cargo fmt --check 通过。Linux x86_64 定向 file_preview、remote_workspace_edit、remote_search、activity_search 合计 44 项通过、0 失败、1 项默认忽略（单独的 release 性能计时）。覆盖深浅和终端配色、宽字符、长路径、Windows 和 UNC 形式、文件名含截断标记、选区空行、按钮和保存状态。未在 macOS 和 Windows 上执行后续阅读器改动。

Linux 独立预览 0.9.5，SHA-256 9f54aaa085d66db31add25825a30537fbb3e1fb542a6e2e34acc98d884857c8c。/opt/herdr-workspace/lab/reader-JtWrTIDg 下隔离 SSH reader 29、edit 23、narrow 25 帧和本地模式 light / transparent 各 14 帧均通过，五个环境已回收。复核 .local/preview/search-aAETsuRx/reader/ 下 workbench-klmksspn/24-lines.ansi、workbench-c24acl8f/17-saved.txt、workbench-7xhoscjz/{23-narrow-reader,25-wide-reader}.txt。旧预览备份 .local/preview/search-aAETsuRx/herdr.previous。最终预览只读查询 apne3-ops-bastion-04、hack4fun 默认服务均在运行，0046、generation 1、协议 22，支持 Files、文本预览、高亮、Git、Search 和彩色缩略图。Kitty 未确认，本机 stale=yes，两端 restart_needed=no。

## 2026-12-26 短文件、末行滚动与编辑验收

hack4fun，herdr-build.37vV8462，953c60c5 加工作区改动。cargo fmt --check 通过。file_preview / preview_ 通过 57 项，单独运行默认忽略的阅读器 profile 通过 1 项（调试构建，仅验证断言）。独立预览 SHA-256 6663af3f4e5160c3f9e46694b9dcf54016105479168334d507f23d670850693b，已核对工作站、构建与远端命名服务。旧预览及帧在 .local/preview/eof-4zyxun0d/。

真实隔离 SSH 下同一 32 行样例，reader/workbench-1vot5k85 为旧版，workbench-8i30vg9i 为修复后。正文 65 行时缩略图从重复到屏底改为止于 32 行，空白行号栏有竖线且不复制。39 行高时下滚后末行从屏幕第 35 行移动到第 23 行（正文 4–42），放大后恢复，原文摘要未变。workbench-oe6tmpac 验证长文地图到底和滚动条拖回顶部。workbench-1pbrnxe7 验证编辑、撤销重做、保存字节、外部修改冲突保护。以上一次性设备已回收。

本机 apne3-ops-bastion-04 和 lab-aio 默认运行 0046，旧版没有 files.edit.v1，仅预览。为手工编辑验收另启 lab-aio 命名会话 reader-eof-4zyx，原生 --remote lab-aio --session reader-eof-4zyx status 已确认 0.9.5 服务运行、协议 22 兼容。真实 PATH 仍为 0046，故 stale=yes。该会话保留，未替换安装或重启默认会话。命名会话仅查状态，编辑实测来自同摘要隔离设备。
