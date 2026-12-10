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
- Begin implementation only after the user's separate authorization; authorization was given on 2026-12-09 after reviewing the reproduced issue and proposed boundary.

## Acceptance criteria

- [x] The pictured Codex queued-question interaction produces the ask dot while the question is outstanding, including when the run is still active, and clears it when appropriate.
- [x] The same Agent remains `working` for runtime/API and automation purposes while it continues running with an unanswered asynchronous question.
- [x] Answering or dismissing the question clears its ask indication; an ordinary queued message or old screen text does not create one in the observed cases.
- [x] Idle, working, finished, and ask are visually distinguishable through their existing Agent-sidebar dot indications.
- [x] The ask indication works in the relevant focused/unfocused and compact/expanded Agent sidebars with automatic Space colors on and off; existing endpoint compatibility and status styles remain intact. Live and synthetic coverage are distinguished in the baseline.

## Out of scope

- Changing runtime `working` to `blocked` merely because an asynchronous question is outstanding, redesigning the four dot styles, or changing sound/toast policies.
- Broad changes to unrelated agents or all question-detection rules. Preserve their existing behavior.

## Remaining limits

- Custom shortcut combinations, extremely narrow windows and Windows foreground-process inspection were not all validated live; the conservative recognition limits and exact checks are recorded in `research/baseline.md`. The prior implementation mechanism and any connection to the color change remain unconfirmed.

## Follow-up: retire the removed fork release wrapper

On 2026-12-10 the user confirmed that the fork's deleted `release.sh` implementation is no longer needed and requested cleanup followed by a commit. Reconcile current command entry points, tests, documentation and fork policy with that decision. Preserve independent build tools, installer safety, explicit remote fork-asset handling and disabled application self-updates. Keep archived task records as historical evidence rather than rewriting them.

- [x] The retired `hako release` entry fails with current build guidance, and active installer/docs guidance no longer directs users to the deleted wrapper.
- [x] Maintenance checks no longer require the deleted script; independent `hako` and installer safety checks remain in place.
- [x] Current fork policy and build documentation describe the retirement while retaining update, remote asset and independent tooling contracts.
- [x] Linux CI, documentation checks and the documented local optimized build pass; other platforms remain explicitly unverified.
