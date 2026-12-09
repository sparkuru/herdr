# Design: Agent sidebar ask indication

## User-visible contract

The Agent sidebar distinguishes idle, working, done, and ask. If a Codex question is still awaiting an answer while the agent continues running, show the ask indicator on its Agent row; after the question is resolved, show the indicator for the agent's current state. An ordinary queued message and historical question text must not trigger the ask indicator. Preserve the existing status colors, Space tinting, selection, hover, and completion behavior.

This is a presentation priority layered over a real runtime fact. The user's chosen behavior requires the runtime/API status to remain `working` while the agent is working; do not represent an asynchronous question by changing that semantic status to `blocked`. The request does not change toast or sound policy.

## Evidence and unresolved mechanism

The screenshot and the static code investigation are recorded in `research/baseline.md`. The immediate parent of color commit `2fd4ad5e` and the current Agent-row code both select the dot from the projected `agent_status`; the color commit does not directly alter the mapping. The exact cause, the earlier observed behavior, and a fresh live pending-question signal are not yet verified. Do not infer from this comparison that the color change was or was not responsible.

## Boundaries and candidate data flow

1. Reproduce the pictured Codex question and identify a reliable, current pending-question signal and its clearing transition. Reuse an existing source if one already represents the independent fact. Any screen-derived signal must use the relevant detection buffer and distinguish live controls from ordinary queued messages and stale scrollback.
2. Treat whether an agent has an unanswered question as a server/runtime fact, separate from lifecycle status. Make it available to clients through an existing compatible mechanism if one fits, or through an advertised optional JSON capability/snapshot projection. Do not assume arbitrary user metadata tokens are a safe reserved channel, and do not change or reinterpret a frozen codec or published endpoint method.
3. In client presentation, choose the existing ask-style dot when the independent question fact is present, without rewriting the Agent's semantic status. Apply the same rule to relevant local/aggregate and expanded/compact Agent rows, while respecting disabled automatic colors and older endpoints that do not supply the optional fact.
4. Clear or refresh the presentation as the actual question resolves, is cancelled, disappears legitimately, the agent exits, a pane is replaced, an endpoint reconnects, or the source becomes stale. Preserve ordinary status behavior when the independent fact is unavailable; never let a stale cue persist as an ask.

The concrete acquisition and transport mechanism must be chosen from live evidence and existing contracts before implementation. If a particular agent manifest needs a change, follow the capture and live hot-reload process in `AGENTS.md`; its named project-local reproduction skill is currently unavailable and must be resolved first. Do not introduce a new dependency or speculative compatibility layer.

## Compatibility and performance

The existing server/API status, `agent prompt`/`agent wait`, status events, sounds, and notifications retain their established semantics. Published endpoint codecs and method shapes are frozen; an optional capability must degrade locally and keep compatible older servers connected. The feature must not become dependent on a private TUI-only socket. Scope the question fact by endpoint and pane identity so identical IDs on different endpoints do not collide.

Do not read terminal snapshots, inspect processes, or perform I/O in pane-scaled render loops. Derive and update any detection fact on the existing event-driven path, then render from prepared state. Preserve hidden-pane parsing and retained-render early exits. If a change widens a multiplicative render/layout path, compare the fixed-geometry 1- and 15-pane profiles using the existing resource-limited `hako` setup.

## Validation approach

Use an isolated live Codex session to check the transitions into and out of a pending question and compare automatic colors on/off. Cover actual runtime `working` and the visible dot independently; also check ordinary queued text, answered/cancelled questions, working, idle, done, and representative focused/unfocused layouts. Exercise configured symbols and relevant local/remote and expanded/compact paths as applicable to the final implementation. Use meaningful engine and projection tests for the selected mechanism; per `AGENTS.md`, do not add tests that freeze captured or invented CLI screens against bundled manifests. Record the CLI version, detection evidence, result, and any unavailable checks.
