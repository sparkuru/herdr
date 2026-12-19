终端文本解析和显式链接共用严格的路径解析器。沿用 pane.link.activate 的视口校验和插件分发，使用可选的 JSON 能力在源端异步读取，未授权的协议、特殊文件、目录和符号链接拒绝。预览状态留在客户端，复用 Reader 和 preview worker，不改冻结 codec。与 Workspace 焦点分离，取消和切换后丢弃旧响应。
