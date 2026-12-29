# Windows ConPTY 托管与整目录覆盖

依赖 handoff-core 的宿主契约。 采用[共用设计](../12-27-explicit-handoff-agent-recovery/design.md)中本阶段的契约和失败处理。

重点边界为 src/platform/windows.rs、scripts/release_full.py。实现 Windows x86_64 用户级托管及原安装目录释放。

先验证脱离启动进程及宿主文件来源，再验证同用户管道与单控制者。两份兼容包实际覆盖整目录，核对原 PID、输出、输入、stop 和旧副本清理。
