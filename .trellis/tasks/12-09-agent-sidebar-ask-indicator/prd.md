# Agent sidebar ask indicator regression

## Goal

Restore a distinct Agent-sidebar status dot for an outstanding ask, while keeping the existing idle, working, and finished dots distinguishable.

## Background

- The user reports that the Agent sidebar should show four distinct dot states: idle, working, finished, and ask. Finished still works, but ask seems not to display correctly after the recent color change.
- The user supplied a screenshot of a Codex Agent with a queued unanswered question: the corresponding Agent-sidebar dot is orange, the working color, while the question is available to answer. A causal link to the color change is not established.
- The user says the sidebar previously showed ask while the underlying Agent continued working, and wants that behavior retained. The prior implementation mechanism remains to be verified.
- The preceding sidebar color task required status indicators to remain unchanged; its requirements and verification are archived in `.trellis/tasks/archive/2026-12/12-08-space-auto-colors/`.

## Requirements

- Identify which state or presentation path is failing in the pictured Codex question before selecting a correction.
- Make the outstanding ask distinguishable in the Agent sidebar, including the pictured case where Codex displays a queued question while the run remains active.
- Keep the background runtime and automation status `working` when an asynchronous question is pending and the Agent continues running; the ask indication takes priority in the sidebar.
- Preserve the other three existing dot states and Space/Agent coloring.
- Recognize only an outstanding question, not an ordinary queued message or stale question text. After the question is answered, cancelled, or otherwise no longer pending, restore the indicator for the actual current state.
- Preserve supported endpoint compatibility, existing agent-status behavior, and current notifications.
- Keep this task in planning until the user separately authorizes implementation.

## Acceptance criteria

- [ ] The pictured Codex queued-question interaction produces the ask dot while the question is outstanding, including when the run is still active, and clears it when appropriate.
- [ ] The same Agent remains `working` for runtime/API and automation purposes while it continues running with an unanswered asynchronous question.
- [ ] Answering or dismissing the question clears its ask indication; an ordinary queued message or old screen text does not create one.
- [ ] Idle, working, finished, and ask are visually distinguishable through their existing Agent-sidebar dot indications.
- [ ] The ask indication works in the relevant focused/unfocused and compact/expanded Agent sidebars with automatic Space colors on and off; existing endpoint compatibility and status styles remain intact.

## Out of scope

- Changing runtime `working` to `blocked` merely because an asynchronous question is outstanding, redesigning the four dot styles, or changing sound/toast policies.
- Broad changes to unrelated agents or all question-detection rules. Preserve their existing behavior.

## Technical investigation still needed

- Capture and compare the live Codex question, runtime status, signal propagation, and rendering with automatic colors on and off; the actual cause and the previous implementation mechanism are not yet confirmed.
