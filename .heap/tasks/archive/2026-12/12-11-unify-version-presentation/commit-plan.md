# Commit and archive plan

The user requested committing and archiving this documentation task. The task's acceptance criteria are complete; the future application implementation remains explicitly deferred.

1. `docs: define fork release version convention` — `.trellis/spec/trellis-plus/fork-release.md`.
2. `chore: archive version presentation task` — move this task to `.trellis/tasks/archive/2026-12/12-11-unify-version-presentation/`, update its internal context references to the archived research path, and commit its records.
3. `chore: record version convention session` — record the work commit in `.trellis/workspace/sparkuru/` and keep `.trellis/workspace/index.md` consistent.

The existing `readme.md` edits are unrelated parallel work and are excluded. Stage only the paths named above, use `--no-commit` for the archive and journal tools, and do not push.

Validation: `git diff --check` on task changes; Trellis task-context validation before and after the archive; confirm the recorded archived task state, all staged paths, commit subjects, workspace indexes and final Git status. This is a documentation-only task, so no full application test suite is run.
