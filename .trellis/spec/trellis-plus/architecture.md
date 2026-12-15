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

## Scenario: Per-client plugin terminal hosts

### 1. Scope / trigger

A plugin terminal is independent of Tab layouts. Its process, terminal state and instance identity belong to the server; visibility, width, focus and composition belong to the owning client. Apply this contract when changing terminal surfaces, their endpoint controls, plugin context or client input routing.

### 2. Signatures

- A plugin declares `[[terminal_surfaces]]` with `id`, `title`, `command` and required `context_mode = "independent" | "acknowledged"`. The example under `examples/plugins/terminal-surface/` exercises the latter.
- `terminal.instance.list` returns a server `boot_id`, eligible clients and instances. `terminal.instance.open` requires `boot_id`, `client_id`, `plugin_id`, `entrypoint`, `cols` and `rows`; `terminal.instance.close` requires `boot_id` and `instance_id`.
- A plugin receives the private `HERDR_PLUGIN_CONTEXT_PATH` JSON file with `version`, `revision`, `endpoint`, `workspace_id`, `tab_id`, `first_pane_id`, `cwd`, `visible`, `cols` and `rows`.
- An acknowledged plugin redraws and flushes, then writes `\x1b]5150;herdr-context-ack-v1;<revision>\x07` to the same PTY and flushes again. Revision is a nonzero canonical decimal `u64` without leading zeroes; ST is also accepted.
- Optional `terminal_host_v1` endpoint capability uses the named request, status and frame controls in `src/protocol/terminal_host.rs`; it does not extend the frozen generation-1 codecs.

### 3. Contracts

Bind every instance, input and side effect to the actual connection and its current boot/instance identity. Clients reject stale endpoint generations, context revisions, dimensions and frames. The authoritative first Pane comes from the current client's unzoomed layout, not a global focus or zoomed surface. Invalidate affected contexts at layout/navigation transactions; perform cwd probes outside the render/resize path and reject stale probe results by instance, Pane, process, revision and probe ID.

Publish a changed context only after the actual PTY resize completes; superseded or failed completions cannot publish it. While an external terminal controller owns the resize lock, pause the owning panel; after release restore geometry and publish a new revision. Acknowledged surfaces cannot display a new context's frame until the current revision is confirmed after PTY parsing. The plugin must not pre-send acknowledgements or claim it redrew when it did not; the host cannot prove plugin honesty. Independent surfaces declare that their displayed content does not depend on Space, Tab, Pane or cwd.

Preserve per-target input order and release leases through focus, popup, resize, endpoint switch and disconnect. Batch only adjacent safe events for one target, with event-count, byte-size and expansion limits; do not merge large pastes or change existing prefix bindings. Existing popup and central graphics behavior must remain intact. A visible host has a separate bounded, fairly scheduled frame slot; hidden or unchanged sources do not trigger presentation. Retire processes outside the headless event loop, keeping installation and capacity leases until cleanup finishes.

### 4. Validation and error matrix

| Condition | Required behavior |
| --- | --- |
| Missing or unknown `context_mode` on a terminal surface | Reject that manifest; old plugins with no surfaces remain valid. |
| Old endpoint, remote workspace or missing capability | Disable only the host action and preserve the connection and terminal. |
| Stale boot, instance, connection, context, geometry or ACK | Reject the affected action/data without disturbing another client. |
| ACK or resize not yet complete | Show a waiting or local failure state; keep input and close available, never relabel old content. |
| Dimensions below 4×2, above 4096 in either direction, or above 120,000 cells | Reject locally; do not resize an unrelated terminal. |
| More than 16 active or closing hosts, or a frame exceeds the transport bound | Report a local capacity/display error; preserve other clients and central frames. |
| Owner disconnects | Detach its instance and start asynchronous cleanup; release/focus-out delivery is best-effort during termination. |

### 5. Good / base / bad cases

- Good: a context-sensitive demo draws Tab B, acknowledges B's revision, and only then is B's frame shown.
- Base: a context-independent terminal remains usable without sending acknowledgements.
- Bad: treat publishing B's context file as proof that a plugin has consumed it, or route its clipboard/bell to the globally foreground client.

### 6. Tests required

Cover real PTY ACK fragmentation, stale revisions and resize completion; two clients with different Space/Tab, swap/zoom and delayed cwd results; startup/exit/disable/disconnect and bounded cleanup; direct observe/control and geometry restoration; input ordering, batching limits, popup priority and Kitty scene preservation. Keep generation-1 fixtures and method-shape tests unchanged. When widening render/PTY paths, compare fixed-geometry 1/15-Pane baselines, including an active host, and state unsupported platform/filesystem scenarios separately.

### 7. Wrong vs correct

```text
wrong:   new context published -> immediately display old PTY screen as new
correct: invalidate old frame -> PTY resize completes -> context published
         -> plugin redraws and confirms -> current frame may display
```

## Independent plugin terminal hosts

A host instance belongs to one connected client and remains distinct from the workspace Pane graph. Preserve the generation-1 endpoint codecs, reject stale boot/connection/instance data, and route input, focus, bell and clipboard effects only to that owner. Each server permits at most 16 active or closing host instances. A capacity failure is local to the attempted open; detach the instance from routing immediately on close, then reap its process off the server loop while retaining the installation lease and capacity slot until reaping completes.

Surface declarations must explicitly choose context-independent output or the acknowledged context protocol. For acknowledged output, do not present a context revision until the plugin's ordered PTY marker confirms it. Publish changed geometry only after the PTY resize completes; superseded completions, stale cwd probes and old confirmations must not update a newer revision. Direct terminal control suspends the owner's host presentation until control is released and the host geometry and context are restored. Layout transactions must invalidate changed first-Pane context before the next central frame; process cwd lookup stays rate-limited and off the rendering loop. An absent confirmation must leave an explicit waiting/error state with usable input and close controls.

## Local file panel and restored Space identity

### 1. Scope / trigger

Apply when changing Space creation, restore, failed Pane move recovery, terminal contexts or the local Files plugin. Space IDs can recur in independent sessions.

### 2. Signatures

- `WorkspaceSnapshot.state_nonce: Option<[u64; 2]>` is optional persisted JSON. `WorkspaceStateIdentity::new(id, saved)` derives a key once from the session data directory, Space ID and saved or fresh nonce.
- `TerminalInstanceContext.workspace_key: Option<String>` is optional JSON. The Files plugin accepts 64 lowercase hex digits and writes `pin-<key>.json` under `HERDR_PLUGIN_STATE_DIR` by atomic replacement.
- `Browser.selection` returns a plugin-local `Selection(revision, root, path)` or None. Repo-wide changes may refer to a path outside the tree root. Explicit activation uses the local preview contract below.

### 3. Contracts

Preserve the nonce on recovery of the same Space, including a failed move that recreates the source. Read the latest host revision before applying input. Use the current client's unzoomed first Pane cwd unless pinned. Keep file and Git work off the host and rendering path. Invalidate pending work on context, root or expansion changes. Acknowledge only after drawing the new visible context.

### 4. Validation and errors

Missing identity disables pins. Missing cwd without a pin shows no directory. An inaccessible pin reports a directory error and allows unpinning. Unavailable Git leaves the tree usable. Hidden panels schedule no scans. Bounded scans expose truncation and never expand symlinks.

### 5. Good, base and bad cases

A restored Space keeps its pin when reordered. A legacy snapshot receives a fresh identity. A different session with the same short ID must never acquire that pin.

### 6. Tests

Run the `workspace_state_key` and `api_pane_move_recovery_restores_removed_source_workspace` tests for identity changes. Use `python3 -B -m unittest discover -s tests/file_plugin` for worktrees, dual XY states, PTY interaction, stale scans and pin isolation.

### 7. Wrong vs correct

Keying a pin by `w1` can mix sessions. Use the host-provided opaque key and ignore the prior scan whenever its generation differs.

### Local desktop activity bar

The client places the dock between the native sidebar and terminal. The width of `ClientShellLayout.activity` comes from the existing sidebar allocation and is persisted as an optional `activity_width` clamped to 4–7 columns. When both panels are collapsed, a capability change may resize the terminal. Keep the render and hit rectangles of vertical HERDR and WORKSPACE labels in sync. Reserve the bottom menu before assigning labels. Use the full-width + for workspace creation only when the activity menu is present. Local terminal host capability and mouse capture are prerequisites. Preserve native compact navigation during keyboard workspace selection, hidden mode and mobile geometry. Render and hit-test buttons against the same rectangle after overlay routing. The first two buttons toggle independent panels. Closing HERDR releases plugin input and returns to the current terminal, including from prefix or copy mode. Retain WORKSPACE visibility and cancel pending plugin autofocus. The local Files plugin uses the same single-row toolbar layout for rendering and mouse targets. Only the active view has a filled label. The diamond shows the current pin state.

When changing sidebar width or collapse state, capture the old dock rectangle before mutation. A changed origin requires a graphics transition and input release. A size change additionally invalidates the acknowledged plugin frame. Drag width is measured from the dock's left edge. Cover these transitions with the `activity_bar_` tests and `dock_resize_hides_stale_kitty_placements_and_restores_main_images`.

### Workspace search surface

Only expose SEARCH when the active local host lists `fork.files/search`. WORKSPACE selects the first eligible non-search surface. Reuse the ordered Close and Open actions. If a switch supersedes an outstanding Open, wait for its instance ID and close it before requesting its successor. Never route early query input to the underlying terminal. Exercise this with `switching_surfaces_retires_the_old_instance_and_superseded_open` and `activity_search_switches_in_place_without_leaking_queries_to_the_console`.

The search process consumes the same acknowledged context and Space pin as files. Keep queries in memory, cancel trailing work on hide or directory changes, and suppress cancelled results. Invoke rg with an argument vector, cap output and elapsed time, and sanitize the text of matches and paths before terminal output. Missing rg affects only the search panel. Run `python3 -B -m unittest discover -s tests/file_plugin` with rg available.

### Desktop frame geometry

When framing a local desktop, use `ClientShellLayout.content` for menu and toast bounds. Keep the frame inset stable when keyboard navigation temporarily replaces the activity rail. Pane and plugin rectangles already include the inset. Subtract it when converting an absolute drag column to a sidebar width. A change in local host availability can resize the pane even when the dock is closed. An oversized retained surface must fall back to clipped composition until the resized surface arrives. Exercise `activity_bar_controls_left_panels_and_returns_focus_to_console` and `dock_retained_pane_patch_keeps_focused_plugin_cursor`.

## Central file preview

### 1. Scope and trigger

The local `fork.files` entrypoint `files` opens a client-only reader over
`pane_surface`. Keep the existing dock placement, terminal PTY, Pane graph and
modal popup priority. Search and SSH endpoints cannot initiate local reads.

### 2. Signatures

The plugin emits OSC `5150;herdr-preview-v1;<revision>;<base64-path>` on
explicit file activation. An empty payload closes the reader.
`terminal_host::Frame.preview` is optional JSON with `serial`,
`focus_request_id` and nullable `path`. Missing preview data means no action.
`StatusEvent::Pending.geometry_only` defaults to false. Neither extension
changes a generation-1 core codec.

### 3. Contracts

Check host instance, accepted frame, context revision, current focus request
and increasing serial before dispatch. Preserve the selection only for an
unlocked resize with the same visible endpoint, Space ID and key, Tab,
first Pane and cwd. Release the previous result receiver on close or
replacement. Keep at most one current read and one queued path per client.
Compose Kitty previews in their own cache using ID `0x20000000`. Occlude
terminal images underneath and crop the preview around higher overlays.

### 4. Validation and errors

Accept absolute UTF-8 paths up to 3000 bytes without NUL. Require regular
files, reject final symlinks and bound reads to 16 MiB. Reject binary data,
unsupported controls and text over 2 MiB. Bound PNG and JPEG to 8,388,608
pixels and 16,384 per axis. Show decoding and graphics capability errors
inside the reader. Keep file I/O and decoding off the client event loop.

### 5. Good, base and bad cases

Selecting B after A displays B even if A finishes late. Old hosts still
display the path. Replaying a coalesced frame after Esc must never reopen A.
Clicking the preview consumes both press and release before resuming terminal
input. Opening a pin prompt dismisses the reader while retaining dock focus.

### 6. Required tests

Run the `file_preview` and `preview_` tests, the endpoint test
`pending_host_invalidates_old_frames_but_keeps_input_focus` and the Files
plugin PTY tests. Exercise live image replacement and window resizing in a
Kitty-compatible terminal. Verify that the original terminal receives the
next input without stray pixels or a forwarded close click.

### 7. Wrong vs correct

Unconditionally invalidating the entire dock context on Pending closes the
reader during a window resize. For a geometry-only notification invalidate
the old dock frame and wait for the resized acknowledgement while keeping
the reader. A changed owner still clears it immediately.

## Direct SSH workspace files

### 1. Scope

Direct SSH and capable Local endpoints share the Rust browser. In auto mode Local gives registered terminal entries priority. With an empty list or a listing error it uses the native provider when both list and local capabilities are present. HERDR_WORKSPACE_PROVIDER=plugin or native selects the local preference. Do not infer file ownership from the registry slot. Only explicit transfer operations may cross the file boundary. Remote browsing never executes a plugin.

### 2. Signatures

`herdr status [--json]` and `herdr --remote <host> [--session <name>] status [--json]` inspect an existing installation without starting a server. Full reports include the target. Optional `server.capabilities.workspace_files` reports files, preview, git and search. The additive extensions tree combines target facts with client constraints using extension_capabilities. Preserve unknown, disabled, unavailable, limited and available separately. Do not execute plugins, start a service or infer terminal graphics from text preview. Intermediaries block direct graphics. Use Kitty graphics protocol evidence for inline preview on unfamiliar direct terminals. An optional one-pixel query has a 750 ms deadline and never blocks startup. Require the matching response ID and measured cell geometry. Discard late replies without extending the deadline. Keep the shared-file transport restricted independently. Test Kitty as the reference with scripts/kitty-graphics-probe.py and inspect placement and deletion. No terminal-specific version list is needed for inline probing.

### 3. Contracts

`src/protocol/files.rs` defines endpoint.files.request.v1 and endpoint.files.response.v1 JSON controls. The welcome advertises files.list.v1, files.read.v1, files.git.v1 and files.search.v1 independently. Request carries boot, id and action. Reply carries id and result. Context resolves the focused Pane on the server. Pin and Fetch require the current connection's root token. Pins are keyed by the server's stable Space identity. The client rejects stale generation, request id and browser revision. Cancel supersedes running work. Keep generation-one core codecs unchanged.

The hidden browser can request Context and tools once without listing files. Keep the editor on a delayed directory snapshot, discard old results and pending actions, and fully reset on connection or focus changes. Negotiate files.local.v1, files.search.options.v1 and files.search.literal.v1 independently. Literal search is target-side, case insensitive, bounded to depth 16, 128 directories, 4096 entries, 1 MiB per file and 16 MiB total. It has fixed exclusions and does not interpret ignore files. Never rescan automatically on a tool error.

Negotiate files.path.v1 and files.command.v1 before queueing input. Check boot, root, Space, Pane and runtime identity again at delivery. Use the raw selection, quote one argument and reject control characters. A queue receipt does not confirm execution. Actions come only from the user's local configuration and require a separate confirmation to execute. clipboard.image.receipt.v1 distinguishes staging, queueing and an unknown outcome. Recheck the original file and runtime on manual recovery.

files.download.v1, files.upload.v1 and files.stage.v1 are independent of preview. Use one operation per connection with one 8192-byte block in flight. Check ID, offset and final size. Publish only after completion, using a directory handle and no-replace semantics on Linux. Expire staged files after one hour or disconnect, with 64 files and 256 MiB per connection. Never replay an unknown commit. The client owns selection, progress display and bounded history. The target owns file I/O and receipts.

Ports bind IPv4 loopback and own only their listeners and SSH children. Workgroup open attaches normally. Explicit restore checks target, session and directories before creating a new tab from a layout allowlist. Never serialize commands, environments or active transfers. Plugin permissions are optional author declarations. CLI confirmation adds no sandbox or remote installation. Missing compatible Herdr remains a connection failure.

### 4. Validation and errors

An unreachable host or missing binary fails the status query without local fallback. A stopped service reports unknown file capabilities. Missing Git, a non-repository folder or missing rg affects only the corresponding action. Reject stale tokens, traversal, links, special files and binary text. Limit each page to 128 entries, previews to 64 KiB and 4096 lines, and searches to 200 matches. Stop requests on hide and cancel obsolete work.

### 5. Cases

A new endpoint can return a text preview without Python. An older compatible endpoint still shows a passive workspace overview. A delayed response from an earlier folder must not replace the selected file.

### 6. Assertions

Run the workspace_files, remote_workspace, remote_file_preview, remote_search and remote_status tests. Verify that the old endpoint retains terminal input, the new one sends no plugin open command, stale replies are ignored, and status never deploys or starts a service.

### 7. Common error and correction

Direct SSH uses the Local registry slot. Inferring local file access from that slot would read a same-named file on the client. Select the browser by launch mode and supply remote text directly to the reader.
