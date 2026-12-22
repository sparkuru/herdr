# 设计
shell/actions.rs 的 PreviewFileLink 经 shell_runtime.rs 进入 open_terminal_link。当前 server/headless/files.rs 校验后由 remote_files::preview_link 只读文本，原 LinkPreview 及核心编解码保持不变。
新增独立协商的 files.link.image.chunk.v1 JSON 动作，携带原 pane 参数、URL 和偏移。每块复核可见目标、版本与视口，复用无符号链接的受限读取及 Data::ImageChunk，沿用 10 MiB 总上限。内容变化时安全中止。
客户端复用 client/remote_browser.rs 的分块校验和图片解码，独立维护链接请求，按连接、代次及请求 ID 匹配。关闭、超时、替换或断线后丢弃旧回复。无需文件树根令牌，不影响浏览器任务。未协商时保持原提示。

## GIF 动画
现有客户端路径识别和服务端文件头校验仅接受 PNG/JPEG。扩展 GIF87a/GIF89a 识别，为远端 GIF 单独协商支持，保持旧端契约。WORKSPACE 和终端链接共享客户端解码与播放逻辑。
后台有界解码，按帧处置方式合成透明和局部帧。限制画布、帧缓冲及极短延迟带来的资源消耗。播放进度属于客户端，在渲染外按可见预览的下一帧时间调度，复用 Kitty 和彩色缩略图显示。隐藏时暂停，关闭、替换或断线时取消解码及定时刷新。
