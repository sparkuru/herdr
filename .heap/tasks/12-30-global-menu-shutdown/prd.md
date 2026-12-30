# 全局菜单与当前服务关停确认
用户已确认创建、固定五项菜单与关停方案并推进。补齐 PORTS 标题悬停。
- settings、keybinds、reload-config、分隔线、shutdown、detach。移除 ports 和动态版本入口，仅调整菜单，保留设置集成提示、活动栏和 prefix+f。
- shutdown 危险色，独立确认框明确主机、Session、进程影响，默认 Cancel，Esc 取消。明确确认仅相当于目标的 herdr server stop。禁止 --all，保留独立转发与其他服务。detach 保留原义。
- 鼠标、键盘、窄屏、防止切换端点误停、旧服务兼容。PORTS 顶部 + ... x 各自悬停及离开恢复。
- 用户明确确认一起调整 PORTS 栏内表单，顺序 SSH host、Remote port、Local port。空 Local 自动跟随，实时预览本机访问地址 → SSH 目标和服务端口。

## ports41 · 用户确认修订
本轮取代此前“栏内表单”要求。侧栏保留列表与管理，新增和编辑改为 Settings 风格的自适应居中弹窗。用户截图 /tmp/codex-clipboard-8WNsDo.png。正常宽度 68–76 格，包含标题和关闭、用途说明、SSH host / Remote port / Local port 及逐项帮助、转发方向和两端说明、Advanced 折叠身份、Cancel 和 Forward。强调色标题、正文色加粗标签、可辨认的输入区和说明、青色本机及蓝色远端。无目标时先聚焦主机，有目标先聚焦远端端口。实时预览，缺值只给简短引导。就近报错保留输入。支持窄屏、键鼠和失焦，保护侧栏、身份及提交语义。全局菜单和停服不在本轮改动范围。

用户已确认 finish43 间距修订。只改 PORTS 字段与说明分组，帮助缩进两格，组间一行，压缩空预览间距，保留紧凑和输入行为。

用户确认 ports44 表单改版，取代 finish43 的三段字段说明与路径教学。左侧加粗标签，右侧独立输入区及占位符，仅有效时显示路径，保留错误提示。
