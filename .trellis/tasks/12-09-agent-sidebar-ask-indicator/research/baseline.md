# Ask indicator: planning evidence

## Report and limits

The user reports that the Agent sidebar should distinguish idle, working, done, and ask; the done indication still works but ask appears absent after the Space/Agent color feature. Their screenshot shows a Codex pane with `Queued follow-up inputs`, one question available to answer, and an orange working dot on its Agent row. The user wants the ask dot while a question is outstanding even if Codex keeps working, without changing its underlying runtime/API status to blocked. They report this previously worked; no independent reproduction of the earlier behavior or causal link to the color feature has been established.

The `codex --version` available in this shell reports `codex-cli 0.174.0`; the exact version of the screenshot's process has not been independently confirmed. The pending question in the screenshot was answered before a reliable live detection capture was obtained. The inherited `HERDR_PANE_ID` did not resolve against the accessible socket; a separate focused Codex pane was visible, but was not assumed to be the same process.

## Existing state and presentation

- `src/detect/mod.rs:9` defines `Blocked` as an agent waiting for human input. `src/app/api_helpers.rs:96` maps it directly to the public Agent status; an unseen idle state instead maps to `Done`.
- `src/client/shell.rs:179` maps blocked, working, and done to the same dot glyph under dot indicators, or to distinct symbols under symbol indicators. `src/client/shell.rs:226` assigns blocked the palette's red and done its teal.
- `src/client/shell/agent_sidebar.rs:291` uses the projected status for configured state text; `src/client/shell/agent_sidebar.rs:328` renders the Agent row background and obtains the icon and its foreground from the status. Local compact and aggregate paths are in `src/client/shell/sidebar.rs:190` and `src/client/shell/endpoint_agents.rs:4`. `src/client/shell/endpoint_agent_state.rs:164` projects completion/idle but leaves working unchanged.
- Commit `2fd4ad5e` added the row background and selected marker without directly changing the status mapping or the Agent status foreground. The immediately preceding Agent-row code also obtained its icon from the projected status. That comparison alone does not disprove the user's observation: the actual former running binary, screen behavior, configuration, and status at the time are not known. A changed background could affect visibility, but the pictured orange dot also warrants tracing the status and ask signal independently.
- In `src/client/shell/tests/space_colors.rs:3`, the agents in the main color fixture use `Working`; `src/client/shell/tests/space_colors.rs:120` compares content with coloring enabled and disabled. Other existing tests cover a synthetic blocked symbol, including `src/client/shell/tests/endpoints.rs:1507`, but the observed issue has not been reproduced in their setup.
- The feature's archived requirements at `.trellis/tasks/archive/2026-12/12-08-space-auto-colors/prd.md` require preserving all status colors and indicators. A correction that changes this policy needs an explicit product decision rather than being assumed.

## Other possible paths

- Ask signals depend on the agent. Codex screen-detection rules at `src/detect/manifests/codex.toml:77` include specific visible submit/confirmation cues, while `src/detect/manifests/codex.toml:105` allows queued follow-up inputs alongside a working timer. Neither the screenshot nor that static rule inspection proves which detector or authority produced the displayed status.
- A transient notification is distinct from the Agent sidebar dot. `src/app/actions.rs:77` suppresses toasts for the active tab and otherwise maps a transition to blocked to a needs-attention toast. `src/client/shell/notification_policy.rs:330` validates delayed notifications against the current snapshot. The user requested the sidebar indication and did not request a change to notifications.
- A distinct concurrent ask fact cannot be obtained by replacing semantic working with blocked: `docs/next/website/src/content/docs/agent-automation.mdx:72` documents that blocked changes prompt/wait behavior, contrary to the user's decision. `src/protocol/wire.rs:1070` carries the existing status, state labels, and token collection, while `src/server/client_shell.rs:151` builds the Agent projection. Evaluate existing mechanisms and compatibility before selecting any representation; do not assume a particular field may be repurposed.

## Investigation needed for a concrete fix

1. Verify the actual Codex version and capture an equivalent queued-question interaction, along with theme, sidebar mode, focus, endpoint, indicator style, and behavior with automatic Space coloring disabled. Avoid changing the user's configuration or running a live prompt without an authorized and isolated reproduction.
2. In a disposable Herdr session, compare the agent's displayed state and the relevant sidebar or notification before, during, and after the prompt. If detection is suspect, inspect the detection source with `herdr agent read <pane> --source detection --format text` and `herdr agent explain <pane> --json`; add ANSI evidence when styling or alternate-screen behavior matters. Do not expose unrelated pane contents in records.
3. Compare the runtime status and any independent pending-question signal with the rendered dot, and trace how that signal is acquired and reaches local and remote clients. Select tests only after locating the defect, preserving the completion path, runtime status, and prior Space-color behavior. Verify that a normal queued message is not mistaken for a pending question.
4. Agent-manifest changes require the real-agent manifest hot-reload workflow in `AGENTS.md`. The named project-local `herdr-throwaway-repro` skill did not appear in the current available-skills catalog or a search of `.agents/skills`; resolve its availability before any work that requires it, and preserve existing user overrides.

## Constraints for any later implementation

- Stay in `planning`; do not run `task.py start` or edit product code without later user authorization.
- Use the `hako` resource limits recorded in `.trellis/spec/trellis-plus/development.md` for any build/test. Preserve published endpoint contracts, selection/hover behavior, and retained-render paths. If a later fix widens a render/layout hot path, compare fixed-geometry 1/15-pane render scaling as specified in `AGENTS.md`.
