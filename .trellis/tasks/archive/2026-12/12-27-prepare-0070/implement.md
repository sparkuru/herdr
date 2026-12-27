ship70-upgrade 负责隔离升级探针，ship70-notes 负责发布说明和清单，主会话协调构建及验收。

ship70-fmt 仅修正 build.rs 格式，ship70-review 复核升级与迁移说明，ship70-pack 准备跨平台打包和整包验收。

cpu70-pump 负责 Linux 托管优化，cpu70-meter 负责独立性能采样，主会话在远端复核。

cpu70-audit 与 cpu70-finalcheck 独立复核，cpu70-latency 验证输入回显，cpu70-compat 验证跨版本恢复与查询，cpu70-pack 核对重新打包。
