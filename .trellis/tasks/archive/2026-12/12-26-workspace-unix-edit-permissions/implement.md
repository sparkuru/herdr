# 执行顺序
1. 对照 edit/unix.rs、编辑版本和 reader 提示，保护同内容换 inode、越界、符号链接与打开后撤权拒绝。先评审写入窗口。
2. Unix 文件操作与行为测试独立实施。阅读器交互串行接入，区分只读、截断、旧端和冲突，窄屏可查看原因。
3. MA 在 lab-aio 用 hako remote just test-one 分别覆盖 workspace_files、remote_workspace_edit、reader_tests。普通账号本地和 SSH 对照 0664、0775、组、ACL、硬链接、父目录只读、部分写、ENOSPC、撤权和断线。macOS 单列。
4. 检查原文件身份、内容、权限、草稿与回执。写错对象、丢草稿或不确定结果重试均阻止交付。回退见设计，更新规范及验证记录。
