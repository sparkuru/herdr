opaque-patch-render 仅 src/client/shell.rs、src/client/shell/composition.rs、src/client/shell/surface_patch.rs。完整合成 blit_pane_surface_with_defaults 映射默认色，但 apply_pane_surface_patch 直接克隆补丁。共享映射，沿用 effective_transparent，仅在生成可显示补丁时应用，保留原始缓存。计算成本只随变更单元增加。
opaque-patch-tests 仅 src/client/shell/tests/popup_focus_projection.rs。通过现有 API 验证增量与重绘一致。保护 retained_surface_patch_updates_only_pane_cells_without_recomposing_chrome、dock_retained_pane_patch_keeps_focused_plugin_cursor、terminal_surface_reset_defaults_follow_theme_only_when_opaque。
MA 负责真实 SSH 复现与修正前后对比，远端 fmt、定向测试、Clippy 及规模核对。禁止本机编译测试。
