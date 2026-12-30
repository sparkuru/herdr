# 预览验收

MA 核查 hdrfix29-config 在 src/integration 内的安装、注册与状态路径。用户报告末尾追加 [features] 后 TOML 重复，已恢复。旧实现按字面表头匹配，dotted keys 等合法写法可遗漏。未读取真实文件，无法判定当时原始写法。改为完整解析后按原始范围更新，重新解析、独占私有原文备份、写前核对。已有 TOML 与 hooks.json 仅在各自改写前备份，保留默认 profile 的单独选择。安装涉及多个文件，后续写入失败仍可能部分完成。静态状态无法判断 CLI 覆盖。

hack4fun 隔离 nextest 旧配置、幂等、备份失败、语法、状态与别名测试在 second 批次通过，修正 Clippy 逆序排序后 fourth 复验通过。集成资产 18+9+29 全过。使用临时样本，没有执行真实集成安装。详见 .local/hdrfix29-{second,assets,fourth}.log。
