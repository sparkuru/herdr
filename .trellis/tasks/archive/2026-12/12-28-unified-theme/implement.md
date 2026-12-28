# 实施与验证
1. 规划确认后启动。MA 核对 catrice 状态并探测 OpenCode 默认配置。复现录屏，记录透明背景报告顺序、主题及实际绘制色。保护 theme_auto_switch、space_colors、workspace_navigation、settings 和 endpoint 现有行为。协调架构、交互和性能风险评审。
2. 冻结客户端配色接口后并行分工。A 负责配置、主题解析和设置预览保存。B 负责行色、对比度、Spaces 和 Agents。C 负责 Tab、活动栏、菜单与 WORKSPACE 一致性。各自维护对应测试，交叉文件由单一负责人集成。SA 不运行构建测试或操作设备。MA 核验差异、补充规范与 docs/next。
3. MA 在 lab-aio 通过 HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote 执行 Linux x86_64 检查。按改动选择 just test-one theme、just test-one space_colors 和设置检查，共享模块变更用 just test 覆盖，避免重复。执行 cargo fmt --all -- --check。扩大渲染路径时用 just bench-render-scale 比较固定尺寸 1/15 窗格。
4. 原生验收 R1–R5，覆盖本地和 SSH、两种相反深浅组合、同深浅换色、缺失与过期报告、超过 16 个项目、禁用自动行色、预览取消与保存失败。记录实际验证与未验证边界，不替换安装。检查 git diff --check 及任务上下文。
