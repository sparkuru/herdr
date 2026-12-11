# Verification

- Scope: documentation and task records only. The desired version and release naming conventions are recorded; application behavior and build tooling have not been changed.
- `git diff --cached --check` passed for the fork release policy before work commit `e2875b3b` (`docs: define fork release version convention`).
- `python3 ./.trellis/scripts/task.py validate .trellis/tasks/12-11-unify-version-presentation` passed for both 10-entry context manifests before archive.
- After the move, the task reports `completed` on 2026-12-11, is absent from the active task list, and both context manifests pass validation against the archived paths.
- `git check-ref-format 'refs/tags/v0.9.5-sparkuru-patch-v0.2.0(0020)'` accepted the example locally; no tag or release was created.
- No application tests or builds were run for this documentation-only change. The unrelated `readme.md` edits were left outside the commit.
