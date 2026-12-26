# 导航快照
herdr1226-tabs，Codex gpt-6.3-astra medium。基线加导航和相应测试。初次 debug 测试编译 SIGKILL。保留同一快照，关闭调试符号在 hack4fun 的 herdr-build.lsuUMtvq 重试。nextest 5e7a0e9e-0a3f-44c6-bcf0-fa2061480c1f 过滤 activity_、remote_search、remote_workspace、dock_，85/85 通过。新增 Prefix+/ 入口，自定义按键优先。实机与搜索列定位另验。

## 集成
参见 [SSH 交互](../12-26-workspace-workbench/verification.md#ssh-交互) 的实际设备、构建、终端帧及用例记录。Linux 4de8345a 验收通过，后续改动另记。

## 2026-12-26 Search 上边框回归

用户截图 /tmp/codex-clipboard-7mLqbw.png，修复前终端帧 .local/preview/workbench1226-HcUbyODB/integrated/workbench-svxa9j2x/10-search.txt。合入页签后路径改占第 1 行，原顶边被删除。draw_toolbar 只画第 0 行，draw_search 绘制路径和输入框，结果从 body 的范围开始。修正 SearchLayout 输入、控件、摘要、页脚和结果区，并让上下边框取输入行相邻行。七行保留一个结果，八行起独立摘要，九行起独立页脚。更短沿用紧凑布局。无协议或查询调度变化。

hack4fun herdr-build.RELSNkKE，远端 fmt 和 remote_search、activity_search 10/10 通过。Linux 0.9.5，d01d32c40b7899d6685df03df8474f47added7254fb89b0e742375a1b13ead6f。隔离设备 /opt/herdr-workspace/lab/search-2NRUWGJE，真实 SSH 场景 search 15 帧、narrow 25 帧通过且已销毁。工作站 .local/preview/search-aAETsuRx/frames/ 下 workbench-mtwj4541/10-search.txt、workbench-aiabfx1k/13-plain-search.txt 及 21-narrow-search.txt 均可见独立路径和闭合四边。校验选项、清空、结果跳转、Git 切换及 86×24 到 164×44。

- lab-aio 快照 herdr-build.SY9SJecv 交叉构建 Search 测试程序，传输前后核对 SHA-256。macOS ARM64 ec2-i-ap-northeast-03（87b39abd4d3572c88cbab0ec99b5e94bdcc928b316aa94b7bcb984029ea84efc）和 Windows AMD64 DESKTOP-PNR0UK6（9d3dd784fbfccc5d0ca6712c149bb804285fad44a925c159fbdf0dff197a383e）原生执行 remote_search / activity_search 各 10 项通过。日志在 .local/preview/search-aAETsuRx/{mac,win}.log。覆盖 Ratatui 画面、鼠标事件和光标，未在这两台机器上做图形终端人工操作，范围不含后续阅读器修改。
