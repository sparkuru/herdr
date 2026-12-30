# 从终端输出打开相对路径和 Markdown 标题

## 目标 · P1

让 Shell 与 CLI 输出中的项目路径可以直接 Ctrl+点击打开。

## 背景

src/app/actions/file_link.rs:50、145 已处理行列片段并排除相对路径。docs/fork-release.md 有三个可验证标题。

## 范围与约束

不执行链接中的命令，不在渲染循环内访问文件系统。

## 验收标准

- [ ] 本地和 SSH 从正确窗格打开同名文件，悬停与点击范围一致
- [ ] 普通 URL、绝对路径、file:// 和行列定位继续可用

## 子任务与建议顺序

- P1 [按来源窗格解析本地与 SSH 相对路径](../12-28-relative-file-links/prd.md)
- P2 [打开 Markdown 链接并定位标题](../12-28-markdown-heading-links/prd.md)
