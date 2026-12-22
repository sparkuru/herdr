# 远程终端图片链接预览与 GIF 动画

## 执行约定
用户选择方案 C。后续新增需求只更新规划，直到用户明确要求开始实施。

## 目标与证据
让普通 shell 和 Agent CLI 中的远端图片绝对路径支持 Ctrl + 左键预览。用户两端版本均为 0045，WORKSPACE 可看图。src/client/shell/terminal_link.rs:52 在请求发送前显示 Remote image preview unavailable。src/client/mod.rs 的 server_graphics_files_allowed 用于保护本机文件访问，应保留。

## 验收
- Files 与 shell 同在 /tmp/nikki 时，path 输出的 /tmp/nikki/ref-style.png 已出现下划线，用户尚未确认点击后的提示。修复后应与 Files 中同图预览一致。
- Files 位于 profile 时，Agent CLI 的 /tmp/nikki/nikki-chibi-v01.png 也能预览，文件树保持原位。
- 保留 PNG 和 JPEG、插件优先、文本和已有本地及 WORKSPACE 预览行为。关闭 Kitty 时使用彩色缩略图。
- 旧端明确降级，拒绝失效链接、越界数据及迟到结果，绝不回退读取本机同名文件。
- 本地和远程的 WORKSPACE、普通 shell、Agent CLI 均支持 GIF。单帧静态显示，多帧按帧延迟和循环次数播放，覆盖 Kitty 和彩色缩略图两种显示方式。
- 验证透明背景、局部帧合成、有限及无限循环。关闭、切换或断开后停止播放并释放资源。损坏或超限文件显示明确提示。
