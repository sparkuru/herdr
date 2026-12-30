# 执行计划（待确认）

1. catrice 分工，MA 独立核验。先在 lab-aio 的隔离环境复现，记录前后台状态、匹配来源、有效状态、完成序号与已读前后。不复制用户会话、凭据或业务内容。真实 Codex 无法隔离运行时明确说明，使用可控 PTY 和合成生命周期验证可证部分。
2. 保护 completion_guard、unpresented_working_completion_projects_done、coherent_presented_surface_acknowledges_completion 和 pending_question 既有覆盖，补故障行为回归。涉及检测清单时先采底部 text/ansi 和 explain，在隔离会话按热重载流程验证，并同步分发契约。禁止用真实 CLI 整屏写死测试。
3. 最小修改后仅远端 Linux x86_64 运行相应回归、格式和 Clippy。若改共享模块则跑全套。触及热路径遵循架构和性能要求。核验构建、对照负例和验收限制，不部署、不操作用户服务、不提交归档。

用户已确认本轮实施。MA 在 lab-aio 的合成 PTY 发现相同进程的 Codex 在后台任务仍在时，规则重载丢失已有完成或吞掉未读完成。基线 .local/finish43-syn4.log 与 syn5.log。独立原生 CLI 普通及带后台进程各一轮均能完成。禁止断言用户现场必经重载。只在检测循环和对应身份比较处理此次已证实误重置，优先 src/pane.rs、src/pane/background_agent.rs。两条检测循环共用判定，仅对同一可信前台进程且无权威切换生效。保留身份不明、释放、换进程与换会话的防护。补合成回归并运行共享模块全量验证。
