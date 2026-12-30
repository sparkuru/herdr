# 验收记录

herdr1229-fragment 与 herdr1229-heading 负责链接片段与标题定位。hack4fun 168 项通过，修复 main.rs 判断后 29 项复验通过。覆盖 fork-release.md 第 17、23、46 行、中文、重复、围栏与行列。支持井号式标题，非完整 Markdown 解析。见 .local/herdr1229-anchor{,2}.log。

## 12 月 29 日预览反馈

hdrfix29-anchor 第二轮。短文跳末尾标题保留全文，长文在可滚动范围内留约三分之一屏上文。以视觉行定位并约束滚动，保留重复标题、中文标题与跳转标记。hack4fun 隔离 nextest 文件预览及笔记联合批次 261/261，详见 .local/hdrfix29-preview.log。已有两端样例包含重复标题和末尾中文标题，交互观感留给用户确认。
