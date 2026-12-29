# Herdr 五项联合更新验收

本轮基于 master 的 fe38fc43 和未提交工作树，复用五个原任务。实际摘要和版本一起标识候选。未提交、归档、发布或替换安装。各项细节按 [进度](integration.md)、[Windows 粘贴](../12-26-windows-bracketed-paste-lf-recovery/verification.md)、[SSH](../12-21-remote-ssh-auth/verification.md)、[Unix 编辑](../12-26-workspace-unix-edit-permissions/verification.md)、[图片](verification.md) 和 [本地复制](../12-21-workspace-files-watch/verification.md) 追溯。早期结果仅用于比较。

## 12 月 27 日复验结论

下文 12 月 26 日的矩阵作为原始记录保留。以下结果更新其中三项。

|项目|最新结果|
|---|---|
|Windows SSH|新 Windows 候选 5 与原 Linux 候选 2 在隔离环境验证。OpenSSH 10.4p1 完整 9/9，重定向查询遇到变更密钥 149 ms 明确拒绝。9.5 只核验原生 SSH 诊断。|
|系统 ConPTY|恢复的 DESKTOP-PNR0UK6 用候选 2 重放，随包链路通过，系统外层在进入应用前已缺字。此前 ELY 运行库通过。未操作真实桌面，未修复系统运行库。|
|原生图片 CoW|保留原测试和二进制，改用独立 Btrfs 的 /var/tmp，单项 2.07 秒通过，跨环境合计 8 项均有通过证据。|

Windows 体验包位于 `.local/preview/integration-1226/herdr-windows-x86_64-preview5.zip`，SHA-256 为 `f4755976443eee18057729217e670bd6e858d7d5e558df5753c4d44d6cbb679a`。请解压到新目录，保持 herdr.exe、conpty、THIRD-PARTY-NOTICES 同级。不要使用实验版本 windows3、windows4。Linux 与 macOS 沿用下表产物。新 Windows 构建只做 SSH 增量检查，未重跑五项全套。详情见 [SSH 记录](../12-21-remote-ssh-auth/verification.md) 和 [选择验收路径](../../../../../scripts/server-lab/README.md#选择最短的有效验收路径)。

## 原生体验

在本机新开的独立终端逐条执行，避免在 Herdr 内嵌套。查询 status 不安装、不启动、不写主机信任。交互连接可能启动服务，请在出现安装、替换或重启确认时核对现有工作。未运行时实际能力未知，连接后从另一终端复查。

只读检查 Linux 目标。

```sh
/home/wkyuu/cargo/repo/42-herdr/.local/preview/integration-1226/candidate2/herdr --remote lab-aio status
```

连接 Linux 目标。

```sh
/home/wkyuu/cargo/repo/42-herdr/.local/preview/integration-1226/candidate2/herdr --remote lab-aio
```

本机默认会话。

```sh
/home/wkyuu/cargo/repo/42-herdr/.local/preview/integration-1226/candidate2/herdr
```

可选的本地隔离体验。新会话用于运行新服务端的文件能力，不改变默认会话。请先确认会话名未被占用。

```sh
/home/wkyuu/cargo/repo/42-herdr/.local/preview/integration-1226/candidate2/herdr --session preview1226work
```

在目标机器的空闲终端先执行以下命令确认位置。

```sh
hostname
pwd
```

远端 repo 入口是符号链接，进入后使用物理路径可确保相邻 plain 目录正确。

```sh
cd /tmp/HERDR_PREVIEW_FILES
```

```sh
cd -P /tmp/HERDR_PREVIEW_FILES
```

本地 repo。

```sh
cd /home/wkyuu/cargo/repo/42-herdr/.local/preview/files/repo
```

从实际 repo 进入非 Git 目录。

```sh
cd ../plain
```

两端 repo 已确认包含暂存、未暂存和未跟踪文件，plain 为非仓库。打开 WORKSPACE 查看 README.md、Git 变更及 RemoteDemo 搜索结果。远端使用原生 Files、Git 和搜索。客户端本地插件仍按自己的匹配规则优先处理链接，不能据此推断远端具有该插件或可读取本机同名路径。默认旧服务的可用能力以实际协商为准。新协议和权限保存的正例来自独立新服务。

### 原有预览基线

以下路径保留旧二进制，仅供对照。

```sh
/home/wkyuu/cargo/repo/42-herdr/.local/preview/herdr --remote lab-aio status
```

```sh
/home/wkyuu/cargo/repo/42-herdr/.local/preview/herdr --remote lab-aio
```

```sh
/home/wkyuu/cargo/repo/42-herdr/.local/preview/herdr
```

## 构建来源和证据位置

在工作站目录 `.local/preview/integration-1226/` 下核对下表。三个主程序均为 Herdr 0.9.5 开发构建，协议 22、endpoint generation 1。默认通道标记来自仓库基础版本，没有发布版本标识。使用真实 SSH 和 `HAKO_REMOTE_HOST=lab-aio HAKO_REMOTE_HOSTNAME=hack4fun ./hako remote`，在 hack4fun 构建。没有在工作站编译、执行测试或 Clippy。构建选项与中途失败见 [进度表](integration.md)。

|平台和路径|快照|SHA-256|
|---|---|---|
|Linux x86_64 `candidate2/herdr`|a1GsJTyF|89055c7032a424cfbeecffffe717dfd8e14028ba0ad17544a5f3d578215ba7e4|
|Windows x86_64 MSVC `windows2/herdr.exe`，须保留旁边的 conpty 目录|XPVwWgcO|39d1c8ac9879f048b9a01929c5c67b9875bf4af485ec019698b926d85f090ee5|
|macOS arm64 `mac2/herdr`|XPVwWgcO|28fbfe8ee318b4f7eca8b8b6d09edd4aee2c9fcb622486e417b6dacdef9e9ca0|

`source2` 包含 src、Cargo.toml、Cargo.lock 和 build.rs，清单 SHA-256 为 ee02208464164c8035fc5aaef5dc981bd784b442159f848ab2c53ae88513817e。各构建、全套和基准快照均与清单逐项一致。集成测试及实验脚本另行版本化，脚本诊断有后续修订。日志为 linux2b.log、check2.log、cross2.log、bench2.log、bench2b.log。第一次候选、Windows 第三次试验和历史安装都不属于交付构建。

- `just check` 在 IgOdkCw2 完成。fmt、Clippy、Nextest 4612 通过 / 21 跳过、维护检查、Windows lint 和文档契约通过。Nextest 8c55535c-e73e-421f-8de3-9fd6a3231fb7。排除的上游发布工作流未执行。文案修订后另跑 `just docs-contract-test` 7/7。冻结 fixture、兼容摘要、发布渠道与自更新开关未改。
- macOS 测试程序 `mac2/tests` 的 SHA-256 为 f6b962ad047a31eb24228515f97bf3b85121c02b9931a3fbe52dac99cf426550。原生 78/78，过滤 4103。Windows 测试程序 `windows2/tests2.exe` 摘要 5381499fb45d19bb90446882affc92c7e2db66b0add0b1f9f86b649ac33d2f74。原生 142/142，过滤 3699。
- `candidate2/{local-status,remote-status,mac-target}.json` 和 `mac2/*.json` 为只读结果。apne3-ops-bastion-04、hack4fun 和 ec2-i-ap-northeast-03 的既有默认服务均为 0050 且兼容，Files、文本、高亮、彩色缩略图、Git 和搜索可用。Linux 查询显示 Kitty 禁用，Mac 未确认，Mac 缺 rg，仅支持字面搜索。工作站报告 server_binary_stale，未重启。不要把这些状态当作新增能力的证明。

## 五项结果

|项目|本轮实现及正例|限制|
|---|---|---|
|A|先红后绿。Windows 已分帧粘贴仅将完整连续的 66 字节四报告恢复为 LF。来源保护、普通 Enter、未知序列、分片及长正文回归通过。真实随包 ConPTY、Herdr 和独立接收器验证中文、Emoji、空行、无提前提交及单次 Enter。|实验来宾的系统外层 ConPTY 在进入应用前丢 Emoji，全文判失败。未用个人剪贴板，未操作真实桌面 Shell、Vim、Codex、编辑器和 Search 粘贴链路。137 组旧样本与 407 LF 历史实验不作本轮证据。|
|B|已保存机器需要额外协商时，新助手在已认证连接上做实时探测。Linux 六组全过，包括一次密码、主机信任、错误和取消、120.24 秒等待、首装确认、MFA 断线重连、密钥口令和 agent。Windows 至 Linux 的控制台、重定向和 Mac 至 Linux 的两种密钥参数顺序均成功。|Windows 变更密钥在重定向时安全拒绝但超时，未返回具体密钥诊断，9 项中 8 项通过。控制台可看到具体拒绝。旧助手沿用原 batch 探测，纯密码仍可能无法通过。Windows 0040 旧目标下载失败、上传不可用。|
|C|Unix 原地写，系统实际权限决定读写，保存重新核对绑定、身份、版本和内容。Linux 本地与 SSH 各 7 项，包括组、ACL、硬链接、只读父目录、拒绝和撤权。窄屏可打开 Details 或 F1。断线、冲突、旧端和草稿验证通过。|写入非原子。短写、ENOSPC 和失去回执应先核对文件并保留草稿，不能盲目重试。故障注入未真实写满磁盘。首次 SSH ACL 点击未到预览，独立重跑通过，原因未确定。Mac 为平台测试，未覆盖多用户 SSH 矩阵。|
|D|新增独立的 files.link.image.chunk.v1、files.image.gif.v1。远端图片不读本机同名文件。PNG 同根与异根、GIF 终端与 WORKSPACE 共 8 项通过。帧上限 256，累计 64 MiB，最短 40 ms。|Kitty 输出和动画时钟为自动化。未直接操作 Agent CLI、实机 Kitty 或同时观察真实后台传输。旧端不具备新能力时对应动作不可用。|
|E|本地 Copy/Paste 和拖入先确认目标。批量上限 128，外部拖入 16。保留源文件，冲突不覆盖。菜单、焦点、取消、主动刷新、监听去重与禁用监听后的刷新已有实测或自动化。|拖入为真实 TUI 接收路径重放，未动用户桌面。未扩展系统剪贴板、目录递归、跨 Workspace 或跨主机复制。|

Linux 真实 TUI 使用 hack4fun 上与候选一致的一次性设备、普通账号和合成 repo/plain。脚本回收的摘要见 run-FNVGnF69、run-9HTVUy5g、run-qJBL2tA4。首轮界面 23/24，独立重跑后 24 个场景均有通过证据。另 4 个重连、冲突、旧服务和旧客户端场景通过。早期候选 1 的刷新和编码证据单列于 run-6Z5kARIO。Windows 目标和 Windows 客户端分别见 windows0040.json、run-qJBL2tA4/windows-status-ujrgh494.json。SFTP 往返只作独立对照。未覆盖 Windows/macOS 的完整密码、首次信任、首装、冷启动、MFA、断线、受限 PowerShell 及 macOS 目标的交互矩阵。

## 性能

原命令 `just bench-render-scale`。首次编译被 SIGKILL，第二次只调高本轮远端容器内存上限至 9 GiB。固定 120×40，单位为微秒，列出组合渲染的中位数和 P95。这是同构建内的规模对比，不能推断相对旧版本的变化。

|场景|1 个窗格|15 个窗格|中位数变化|
|---|---:|---:|---:|
|后台工作区，宿主隐藏|1005 / 1467|1075 / 1117|+7%|
|后台工作区，宿主可见|1367 / 1428|1390 / 1428|+2%|
|活动窗格，宿主隐藏|1035 / 1101|1156 / 1202|+12%|
|活动窗格，宿主可见|1373 / 1463|1457 / 1551|+6%|

基准 7/8。native_file_render_scale_profile 要求保留写时复制源文件，本轮实际进入解码回退，在 native_graphics.rs:1061 失败。未改断言。关闭和断开后的 GIF 调度释放由自动化验证。

## ELY、环境回收和回退

个人 Windows 主机 vxworks-dev 恢复可达。确认 ELYTerminal 已加载的 ConPTY 1.24.2610.01001，校验签名和摘要，使用私有目录的运行库副本。在独立控制台中，ELY 外层把 3 个 LF 编成三组四报告。经候选和内层 OpenConsole 接收后逐字匹配，含中文、Emoji、空行，按 Enter 前未提交。详见 ely/pass.log。此项为运行库实机重放，未测试桌面输入。windev-iidaro 的 DESKTOP-PNR0UK6 后续仍不可达，未用个人机代替常规测试。

已回收个人机新目录、Mac 临时目录、一次性 Linux 设备和转发。KVM 前台 0040 服务已停止并确认未运行。核对 PID 和差分盘后通过本轮监视器关机，qemu-img check 无错，回收独立磁盘、固件和 TPM，保留原始基盘和固定凭据。默认服务、安装、个人 SSH 配置和已有工作均保留。使用原预览路径可回到旧客户端。已执行的文件复制或编辑不会因为切换客户端而自动撤销，保存失败时应先对比磁盘及草稿。

## 任务与审查

五个原任务均保持 in_progress。两份 12-26 未跟踪目录原地保留。MA 与 Catrice 各作业使用 Codex gpt-6.3-astra、medium，无全局偏好变更。herdr-workspace-integration-1226 已 end。九个作业后缀和末轮为 paste 2、ssh 9、unix 3、images 3、copy 3、probe 7、conpty 5、winssh 5、ely 3。ssh 记 partial，其余限定职责通过，不能推断未覆盖的平台组合已验收。catrice-end.json 统计未缓存输入 434329、输出 86779。五项 validate 和 list-context 已复核。未自动提交日志。

## 12 月 27 日回收与边界

快速验收 3 项 46.8 秒，完整 9 项 114.9 秒。Windows 原生聚焦测试 11 个不同用例分组通过。新旧测试程序均发现桥接取消和排空按此顺序在同一进程运行会卡住，分进程通过，未认定组合问题已解决。测试与计时细节见 SSH 记录。已回收 windev 私有目录、Btrfs 挂载、临时磁盘和两台一次性 Linux 目标。一次性 Windows 差分盘只通过本轮监视器退出，核实进程、端口和磁盘完整性后回收，保留基盘。无安装替换、服务重启、提交或发布。

## 仓库验收与后续分发

2026-12-27 用户同意按仓库范围收尾这五项。归档覆盖上文有证据的功能和回归结果。原始任务清单与失败记录保留，未验证的组合不计为通过。后续分发时按最终发行包核查以下边界。

- Windows 使用完整随包 ConPTY，在真实桌面验证中文、Emoji、空行及 Enter，分别检查粘贴到终端、编辑器和搜索框，以及桌面文件拖入。
- SSH 按拟支持的平台补查密码、首次信任、重连、受限 PowerShell 和旧端能力差异。桥接取消与排空测试隔离运行，同进程连续运行的超时另行排查。
- macOS 多用户权限对照、真实 Kitty 和 Agent CLI 图片预览及后台传输并行场景仍需按目标环境验证。原地写入存在非原子窗口，失去回执须先核对磁盘和草稿。
- 按仓库 .release 规则从已确认提交构建。用上一个稳定包 0050 做性能基线，核对目标架构、版本、许可证和摘要。当前开发产物不作为正式发行包。

仓库归档基于本地功能提交 `7ea9a0b13945ad8e5d5f73422c987cf3e73dd743`。提交前的最终源码清单 source6 与 lab-aio 快照 xr4LXtYJ 一致。`just check` 通过，Nextest 281d9fa6-08ae-449d-8dba-0cddca3a61eb，4612 通过、21 跳过，另有维护、Windows lint 和文档契约检查。日志为 .local/preview/integration-1226/archive1227.log。此项更新前文的开发阶段记录，未开始分发。
