# 阶段 1 修改前渲染基线

- 日期：2026-12-11；Linux x86_64；HEAD `f4b0ad89`，产品代码尚未修改。容器使用 `hako` 默认 2 CPU、4 GiB 内存。
- 首次执行 `./hako just bench-render-scale`。主渲染规模测试完成，但该配方以名称子串匹配了 7 个手工基准，其中 `native_file_render_scale_profile` 在要求 CoW source retention 的场景失败，因此整个配方失败（6 passed / 1 failed，recipe exit 101）；不能称为完整基准通过。
- 失败发生在修改之前。诊断时，在相同容器 `/var/tmp` 创建的文件执行 `cp --reflink=always` 返回 `Operation not supported`；相关原生图像快照只接受内核 CoW，`native_file_render_scale_profile` 在检测到解码回退时主动断言失败。该诊断支持当前容器不具备此测试所需的文件系统能力；图像 CoW 场景未取得完整基线。
- 随后针对配方的核心规模测试执行 `./hako cargo test --release --locked --bin herdr server::render_scale_benchmark::render_scale_profile -- --exact --ignored --nocapture --test-threads=1`：1 passed。使用精确过滤是为了在报告上述失败的同时取得原配方要求的 1 / 15 Pane 主路径数据；不代表原生 CoW 图形场景通过。

## 核心路径，median 微秒

| 场景 | 1 Pane / Space | 15 Pane / Space | 15 相对 1 |
| --- | ---: | ---: | ---: |
| 后台 Space：服务端 surface | 404 | 405 | 1.00x |
| 后台 Space：客户端组合 | 245 | 264 | 1.08x |
| 后台 Space：合计 | 651 | 670 | 1.03x |
| 活动 Pane：服务端 surface | 418 | 500 | 1.20x |
| 活动 Pane：客户端组合 | 283 | 279 | 0.99x |
| 活动 Pane：合计 | 694 | 774 | 1.12x |

后台 Space 每个有一个填充 Pane；活动 Pane 位于同一 Space。该手工基准还覆盖了多客户端快照和编码场景。变更后使用相同容器限制、精确过滤器与几何复测并报告差异；有条件时另在支持 CoW 的环境补测原生图像场景。原配方首次失败日志保存在本机会话期间的 `/tmp/herdr-dock-render-baseline.log`。
