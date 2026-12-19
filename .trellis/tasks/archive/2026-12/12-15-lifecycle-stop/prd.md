# 本地及远端停止全部会话

[父任务](../12-15-herdr-lifecycle/prd.md) · 阶段 6 · 前置阶段 1

## 交付范围

增加 herdr server stop --all 和 herdr --remote TARGET server stop --all。限定选定主机和登录用户的当前 Herdr 实例，列出默认及命名会话，提示窗格进程会结束。

## 验收

- [ ] 汇报逐会话结果，已停止可重复执行，部分失败返回非零。
- [ ] 保留会话数据，不误停其他用户、其他实例或主机。
- [ ] 原单会话命令行为不变，远端维护不启动服务。
- [ ] 同一用户的旧服务与独立新根并存时只停止选中实例。

## 对照位置

src/cli/server.rs、src/session.rs、src/remote/args.rs

## Master 验收记录

OpenCode `ses_d734e1528ffeU2cUqIZ1m3auc2` 实现，Master 审查并在 lab-aio（hack4fun）的隔离工作区验证。实现提交 `1982404f`，变更范围见该提交。

与 04 的 104 项针对性测试通过。hack4fun 真实启动独立 HERDR_HOME 下默认及 named 服务，server stop --all 两项均停止且退出码为零，再次调用均报告 already stopped。只使用隔离实例。远端维护按已安装程序执行，未停止真实登录用户服务。
