# 打开 Markdown 链接并定位标题

## 目标 · P2

在文件预览中定位终端链接指向的 Markdown 标题。

## 背景

src/app/actions/file_link.rs:50、145 已处理行列片段并排除相对路径。docs/fork-release.md 有三个可验证标题。

## 范围与约束

依赖 relative-file-links。限定文件预览定位，不建设新的 Markdown 编辑器。

## 验收标准

- [ ] 分别验证 ./docs/fork-release.md 后接 #native-builds、#offline-full-package 和 #build-identity-and-distribution
- [ ] 重复标题、中文、缺失锚点有确定结果，缺失时仍可查看文件
- [ ] 区分标题、文件名中的井号及 #L31C3，保留网页链接行为

[返回父任务](../12-28-terminal-links/prd.md)
