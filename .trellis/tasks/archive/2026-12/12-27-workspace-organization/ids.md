# M3 终端标识接口

UI 用 `crate::terminal::TerminalId::short(&id)`，签名为 `pub(crate) fn short(id: &str) -> &str`。显示 `term_` 后的前 8 位，不足 8 位保留完整 ID。复制和发送请求始终用完整 ID。

- `herdr agent attach 0123abcd --workspace w1`
- `herdr agent terminate 0123abcd`
- `herdr --session review agent takeover 0123abcd --from default --workspace w1`

指定完整 `term_…` 沿用原 API。裸 8 至 48 位十六进制前缀在来源会话中唯一才执行。挂载和结束查询 agent.pool.v1。接管使用 --from 指向的本机原始会话 socket，合并 agent.pool.v1 和 pane.list。歧义时列完整候选并停止。通过 --machine 接管须指定完整 ID 和来源，避免查询本机同名会话。

将位置参数换成 `--interactive` 可在终端按编号选择，回车取消。接管时可省略 --from 来选择运行中的来源会话。结束需再次确认。交互使用 stdin 和 stderr，stdout 保留 API 输出。
