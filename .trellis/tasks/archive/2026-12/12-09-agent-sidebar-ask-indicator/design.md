# Design: Agent sidebar ask indication

## User-visible contract

The Agent sidebar distinguishes idle, working, done, and ask. If a Codex question is still awaiting an answer while the agent continues running, show the ask indicator on its Agent row; after the question is resolved, show the indicator for the agent's current state. An ordinary queued message and historical question text must not trigger the ask indicator. Preserve the existing status colors, Space tinting, selection, hover, and completion behavior.

This is a presentation priority layered over a real runtime fact. The user's chosen behavior requires the runtime/API status to remain `working` while the agent is working; do not represent an asynchronous question by changing that semantic status to `blocked`. The request does not change toast or sound policy.

## Evidence and unresolved mechanism

`research/baseline.md` records an isolated reproduction with Herdr 0.9.5 and Codex 0.174.0: while runtime status was `working`, the current Codex composer showed a queued, unanswered question. The title reported `Action Required`, and the status returned to idle with the question removed when the test turn ended. A separate ordinary question correctly became `blocked` and cleared on answer. The earlier observed behavior and any causal connection to the color commit remain unverified.

The queued-question controls provide a live question-specific signal. Answering, skipping, two simultaneous questions and a narrower pane were verified; custom keys and a simultaneous question-plus-message queue remain live coverage limits. The OSC title is conditional on Codex's title settings and covers other actionable views, so do not treat that title alone as proof of a pending question. Codex's program status intentionally continues reporting working while an asynchronous question is pending. Herdr skips ordinary screen detection under program authority and projects only lifecycle status to the sidebar; adding a higher-priority blocked rule would not solve the independent fact and would break the agreed runtime semantics.

## Boundaries and candidate data flow

1. Acquire a current, question-specific fact from the existing bottom detection buffer, scoped to Codex and the current composer block; require the observed queued-question controls together rather than matching isolated words or historical output. Prefer a structured, reliably clearing event if one is subsequently evidenced. See the baseline for the live checks and remaining control/width limits.
2. Keep acquisition independent from the lifecycle detector. In particular, it must operate when program status or hook authority suppresses ordinary screen-state detection, without overriding those authorities. Rescan on changed detection content or when the terminal reports its text cache cannot be reused. Check a known owner's identity on a one-second cadence while working and immediately on question transitions; do not repeatedly traverse process trees for the same unidentified foreground group. Clear on process replacement/exit and source loss, and trigger presentation refresh when the fact changes even if the lifecycle status does not.
3. Treat an unanswered question as a server/runtime fact, separate from lifecycle status. Transport it using a new, advertised optional JSON companion modeled on `EndpointAgentCompletions`, with endpoint/pane identity plus boot, revision and connection-generation checks. Preserve frozen codecs and existing API method meanings; older endpoints without the companion fall back to existing status behavior.
4. In client presentation, give the existing ask-style dot priority when the independent fact is present, while leaving the underlying agent status and status text intact. Apply this to local/aggregate and expanded/compact Agent rows, respecting auto-color settings, stale-endpoint appearance and configured symbols. Never inspect terminal content in rendering.
5. Clear or refresh the presentation when a question is answered, cancelled or no longer current, a pane is replaced, an agent exits, or an endpoint reconnects. Do not carry the fact across endpoint identities or generations. Preserve other status colors, notifications and completion behavior.

If an agent manifest is changed, its schema must remain compatible with released engines: plan an explicit engine-version/catalog transition, update the validator and use the required live manifest hot-reload process. The original project-local reproduction skill was recovered from repository history and must not be restored into the fork's excluded paths. Do not introduce a new dependency.

## Compatibility and performance

The existing server/API status, `agent prompt`/`agent wait`, status events, sounds, and notifications retain their established semantics. Published endpoint codecs and method shapes are frozen; an optional capability must degrade locally and keep compatible older servers connected. The feature must not become dependent on a private TUI-only socket. Scope the question fact by endpoint and pane identity so identical IDs on different endpoints do not collide.

Do not read terminal snapshots, inspect processes, or perform I/O in pane-scaled render loops. Derive and update the fact on the existing detection/event path, refreshing the text on revision changes or a non-reusable read, then render from prepared state. Preserve hidden-pane parsing and retained-render early exits. Any added pane-scaled detection work needs an explicit frequency/cardinality review; if rendering or layout is widened, compare fixed-geometry 1- and 15-pane profiles using the existing resource-limited `hako` setup.

## Validation approach

Use an isolated live Codex session to check the transitions into and out of a pending question and compare automatic colors on/off. Cover actual runtime `working` and the visible dot independently; also check ordinary queued text, answered/cancelled questions, working, idle, done, and representative focused/unfocused layouts. Exercise configured symbols and relevant local/remote and expanded/compact paths as applicable to the final implementation. Use meaningful engine and projection tests for the selected mechanism; per `AGENTS.md`, do not add tests that freeze captured or invented CLI screens against bundled manifests. Record the CLI version, detection evidence, result, and any unavailable checks.
