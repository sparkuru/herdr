# Herdr Architecture and Code Examples

`Cargo.toml` defines the root `herdr` application and `crates/ghostty-vt` workspace member. Trellis 0.6.17 currently discovers only `ghostty-vt` as its default package; that discovery is not the scope of this project. Read this shared policy for root application tasks too. The generated `ghostty-vt/backend` spec remains scaffolded, so use these actual source references and the full rules in `AGENTS.md` rather than assuming its placeholders describe the code.

## Boundaries

- Keep application data separate from terminal runtime: inspect `src/app/state.rs`, `src/app/runtime.rs` and `src/terminal/` before changing their interaction. Use the real state constructors in tests when PTYs are unnecessary.
- Compute view state before drawing. `src/ui.rs` contains `compute_view_with_runtime_registry` and `compute_view_internal`; UI helpers such as `src/ui/panes.rs` and `src/ui/tab_surface.rs` render from their inputs. Preserve the state/render boundary and existing mouse-first interactions.
- Put substantial OS behavior in `src/platform/` and gate platform-specific imports and functions. Runtime facts belong on the server/API path; TUI selection, layout and presentation remain client-local. Treat the stable endpoint codecs and published method shapes as compatibility contracts.
- For render, resize, PTY, detection and frame-fanout changes, account for frequency multiplied by panes and clients. Preserve hidden-pane and retained-render exits; use `just bench-render-scale` where the project rules require scaling evidence.

## `ghostty-vt` examples

- `crates/ghostty-vt/src/lib.rs` defines `Error`, implements `Display` and `std::error::Error`, and converts `ffi::GhosttyResult` through `GhosttyResultExt::into_result`. Follow the existing `Result` path instead of adding production `unwrap()` calls.
- The same file's `Terminal::new`, `Terminal::resize` and screen accessors show the wrapper's owned terminal and FFI boundary. Its `terminal_and_render_state_smoke_test`, `active_screen_and_cursor_visibility_contract` and `borrowed_screen_row_cells_match_owned_cells` tests illustrate behavior and ownership checks against the real wrapper.
- `crates/ghostty-vt/build.rs` selects a target, invokes the vendored Zig build and reports the required Zig version on failure. Preserve `vendor/libghostty-vt.patches.md` and the corresponding patch files when changing vendored behavior.

For other code, consult neighboring modules and unit tests before deciding on a pattern. Rust logging uses `tracing`, and production code must not introduce `unwrap()`; see the universal conventions in `AGENTS.md` for exceptions and platform rules. There is no project-wide database convention established by the generated scaffold.

## Space sidebar color identity

`src/client/shell/space_colors.rs` resolves sidebar colors from the endpoint ID and workspace ID. Space and Agent entries on the same endpoint must use the same normal background for the same workspace, including when Agent rows omit the workspace token. The assignment must not depend on labels, sorting, grouping, scrolling or Agent count; it is client presentation and must not extend a published endpoint codec or session snapshot. Different endpoints are separate ID namespaces, although a finite palette can repeat.

`[ui.sidebar] auto_space_colors` defaults to `true`. With it disabled, preserve the original focus and navigation backgrounds. With it enabled, fill the whole desktop Space or Agent entry, use a stronger same-hue background and a thin gutter marker only for the selected entry, and gently brighten only the hovered entry. Preserve unselected text/token foregrounds, all status indicators, and stale-endpoint cues. The user authorized lightening selected text only where needed to keep it readable on the dark background. Compact and expanded views must agree; mobile is separate. Tests in `src/client/shell/tests/space_colors.rs`, `endpoints.rs`, and `workspace_navigation.rs` exercise these contracts. Rendering must not perform I/O or allocate per cell; use the render-scaling profile when widening this path.

`Palette::sidebar_bg` can be `Color::Reset`, so the visible sidebar may inherit a terminal background with a different light/dark appearance from `panel_bg`. For a dark sidebar, derive subtle tints from the actual sidebar or host background rather than the light theme's panel background. Evaluate generated row colors against the actual text and status foregrounds; test a light theme with a transparent sidebar on a dark terminal as well as genuinely light and dark themes. Include workspace IDs beyond one short palette cycle; a 16-color modulo gave real Spaces identical backgrounds despite passing tests of the first 16 sequential IDs.

For a transparent (`Color::Reset`) sidebar, use the reported host background RGB for automatic row colors. If it is unknown or stale after a host appearance change, preserve the previous row styles until a fresh background report arrives; a live host appearance change must repaint the sidebar. The fresh RGB remains authoritative even when its brightness differs from the appearance report. A named or indexed sidebar color whose actual RGB cannot be resolved also keeps the previous row styles rather than guessing from the panel color.

## Remote bridge test fixture framing

The remote bridge expects its output-ready marker on a line of its own. Both the POSIX and Windows remote commands emit a newline before the marker. The child process fixture in `src/remote/process.rs` must do the same: libtest may print its startup message without a trailing newline, which otherwise joins that message and the marker and produces a false early-EOF failure in the bridge tests.

## Scenario: Concurrent agent question indication

### 1. Scope / trigger

A running Codex turn can leave a question pending while its lifecycle remains working. This fact crosses screen detection, runtime state, API projection and the Agent sidebar; it must not replace the lifecycle state or affect automation that waits on it.

### 2. Signatures

- `AgentInfo.pending_question: bool` is an optional JSON field, defaulting to false and omitted when false; `agent_status` retains its existing meaning.
- The advertised `agent_questions` endpoint capability carries optional `endpoint.agent-questions.v1` control data: `{ "boot_id": string, "revision": u64, "pending": [pane_id, ...] }`. It accompanies the corresponding snapshot instead of extending a frozen codec.
- A manifest rule with `pending_question = true` requires `min_engine_version >= 4` and a screen region; it cannot also set lifecycle or skip-state outputs. `pending_question_in_manifest` evaluates it independently of the winning lifecycle rule.

### 3. Contracts

Only the indicator for a working Agent with a current pending question receives the existing ask icon/color; status text, Space indication, notifications and automation remain tied to the actual lifecycle. An ordinary queued message must not become a question. Acquisition uses changed detection content, including when a program status owns lifecycle; a terminal read that reports itself non-reusable must be refreshed even without a revision change. Do not depend on user scroll position or an optional terminal title. A screen-based `skip_state_update` viewer match suppresses question evidence. Before accepting a candidate, confirm that the identified Codex process still owns the foreground job; if ownership cannot be established, suppress the independent fact and retry. After session or owner replacement, first observe the controls absent in the verified foreground before accepting another question. Limit and rate-limit ownership probes: an ordinary pane with no previously confirmed question owner needs no probe, and a known owner uses the lightweight identity path until its foreground group changes. Client projection is scoped to endpoint, pane, connection generation, boot ID and snapshot revision; missing, stale or disconnected data clears the indicator. Session and runtime replacement must reject old scan observations.

### 4. Validation & error matrix

| Condition | Required behavior |
| --- | --- |
| Question rule with engine below 4, OSC region, or lifecycle output | Reject the manifest as incompatible or invalid. |
| Current working question disappears, is answered or skipped | Clear the independent fact and restore the normal working indicator. |
| Old observation, unconfirmed foreground, mismatched snapshot/generation, endpoint offline or missing capability | Do not project a stale ask indicator. |
| Older compatible client | Continue using the unchanged snapshot/codec; optional control data is ignorable. |

### 5. Good / base / bad cases

- Good: a running agent has `agent_status: "working"` and `pending_question: true`; the Agent dot signals ask while its status label remains working.
- Base: an ordinary queued message or a vanished question has no `pending_question` field and uses the normal lifecycle indicator.
- Bad: infer a question from the optional title or historical scrollback, or change `agent_status` to blocked solely to color the dot.

### 6. Tests required

Use synthetic manifests for separate question/lifecycle matching, viewer suppression and validation, and test scan epochs, session replacement, endpoint boot/revision/generation, offline clearing and focus/color projection. Preserve frozen endpoint compatibility tests. For agent-specific rules, capture the actual detection buffer and use the live manifest hot-reload loop from `AGENTS.md` for pending, open, answer/skip and adjacent non-question states; do not freeze a CLI screen or rule ID in unit tests. When pane-scaled rendering changes, run the prescribed 1/15-pane render profile.

### 7. Wrong vs correct

```text
wrong:   screen question -> agent_status = blocked -> API wait behavior changes
correct: screen question -> pending_question = true -> Agent indicator only
         program lifecycle remains working until the agent reports otherwise
```
