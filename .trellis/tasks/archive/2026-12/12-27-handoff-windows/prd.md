# Windows ConPTY 托管与整目录覆盖

实现 Windows x86_64 用户级托管及原安装目录释放。

## 前置条件
依赖 handoff-core 的宿主契约。

## 验收
先验证脱离启动进程及宿主文件来源，再验证同用户管道与单控制者。两份兼容包实际覆盖整目录，核对原 PID、输出、输入、stop 和旧副本清理。

遵守[父任务需求与范围](../12-27-explicit-handoff-agent-recovery/prd.md)，不扩大其他子任务职责。

## 服务异常退出
在原生 Windows 来宾中单独模拟主服务崩溃，验证 ConPTY 宿主存活、重新接管和输入仅一次。
