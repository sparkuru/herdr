# M2 实施顺序

依赖：M1 的 handoff-core 定义契约时一并审查身份字段。完整验收在 M1 通过后进行。

1. 对照 src/terminal/id.rs、src/terminal/state.rs、src/app/state.rs、src/server/headless/reattach.rs 及现有测试，按[总计划](../12-27-agent-lifecycle-roadmap/implement.md)核对风险和前置证据。
2. 复用 TerminalId，核查跨进程分配碰撞。将逻辑身份、活实例代次、可选面板绑定和控制权凭据分离。提供只读发现与能力协商，私有票据不出现在列表里。
3. 终端解绑后可发现，双重认领仅一次成功。旧票据、重用 PID、重名及陈旧登记不误接管。旧版状态仍可读，单凭 ID 不可写入。
4. 主会话按总计划远端运行相关检查，初始过滤词为 terminal，按实际新增测试名补齐。记录未覆盖项和失败时的归属状态。
