# Heap initialization and recovery

This shared checkout migrated from Trellis 0.6.17 with `heap migrate`. Preserve the project-owned `.heap/mainline.md`, `.heap/spec/trellis-plus/`, tasks and journals. Keep the existing policy directory name so task manifests resolve.

1. Review the checkout, Git status, `AGENTS.md`, the mainline, shared policy index and project scripts. Recover missing tracked runtime files from the appropriate repository revision. Avoid initializing over existing data.
2. Run `./.heap/bin/heap context --mode startup`, `./.heap/bin/heap context --mode packages` and `./.heap/bin/heap task list`. Inspect the local identity before using `./.heap/bin/heap developer`. Keep identity and runtime pointers local.
3. Keep optional Codex integration files under ignored `.agents/` and `.codex/`. Check `heap integration doctor codex` and verify actual hook delivery in a fresh session. Preserve customized settings and check for stale paths after migration.
4. Register the shared index and applicable details in both task manifests as described in `AGENTS.md`. Validate the task and review `./.heap/bin/heap task list-context <task>`. Verify worker injection separately.
5. Before updating, inspect the installed version, local changes and backups. Subsequent edits can block automatic migration rollback. After an authorized update check package declarations, commit settings, project policies, tasks, notices and platform files. Keep generated backups private.
