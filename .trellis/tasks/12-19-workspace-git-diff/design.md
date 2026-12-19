src/remote_files 在仓库侧获取只读差异，src/protocol/files.rs 通过可选 JSON 能力传输。file_connection 和 remote_browser 仅对可见差异定时请求，复用现有选择失效逻辑。file_preview.rs 处理颜色与跳转。保留旧端文件查看和既有编码。
