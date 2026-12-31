# Herdr Architecture and Code Examples

`Cargo.toml` defines the root `herdr` application and `crates/ghostty-vt` workspace member. Heap 0.6.17 currently discovers only `ghostty-vt` as its default package; that discovery is not the scope of this project. Read this shared policy for root application tasks too. The generated `ghostty-vt/backend` spec remains scaffolded, so use these actual source references and the full rules in `AGENTS.md` rather than assuming its placeholders describe the code.

## Boundaries

- Keep application data separate from terminal runtime: inspect `src/app/state.rs`, `src/app/runtime.rs` and `src/terminal/` before changing their interaction. Use the real state constructors in tests when PTYs are unnecessary.
- Compute view state before drawing. `src/ui.rs` contains `compute_view_with_runtime_registry` and `compute_view_internal`; UI helpers such as `src/ui/panes.rs` and `src/ui/tab_surface.rs` render from their inputs. Preserve the state/render boundary and existing mouse-first interactions.
- Put substantial OS behavior in `src/platform/` and gate platform-specific imports and functions. Runtime facts belong on the server/API path; TUI selection, layout and presentation remain client-local. Treat the stable endpoint codecs and published method shapes as compatibility contracts.
- For render, resize, PTY, detection and frame-fanout changes, account for frequency multiplied by panes and clients. Preserve hidden-pane and retained-render exits; use `just bench-render-scale` where the project rules require scaling evidence.

## Stopping the connected server

- Use the additive `server.stop.v1` endpoint method with empty parameters only after explicit advertisement. Preserve the existing CLI `server.stop` API, its exclusion from shell commands and all frozen generation-one shapes.
- Bind confirmation to the visible host, session, endpoint, generation and server boot. Require the same online active target at dispatch. An occupied command lane, a changed connection or missing capability cancels the request. Never enqueue for later delivery, retry ambiguous results, fall back to another socket or invoke a host-wide stop.
- Check server boot, active surface and command availability before requesting the normal API stop. Respect handoff reservations. Exercise stale confirmations and legacy rejection, plus a disposable named session alongside an independent process and Ports listener.

## `ghostty-vt` examples

- `crates/ghostty-vt/src/lib.rs` defines `Error`, implements `Display` and `std::error::Error`, and converts `ffi::GhosttyResult` through `GhosttyResultExt::into_result`. Follow the existing `Result` path instead of adding production `unwrap()` calls.
- The same file's `Terminal::new`, `Terminal::resize` and screen accessors show the wrapper's owned terminal and FFI boundary. Its `terminal_and_render_state_smoke_test`, `active_screen_and_cursor_visibility_contract` and `borrowed_screen_row_cells_match_owned_cells` tests illustrate behavior and ownership checks against the real wrapper.
- `crates/ghostty-vt/build.rs` selects a target, invokes the vendored Zig build and reports the required Zig version on failure. Preserve `vendor/libghostty-vt.patches.md` and the corresponding patch files when changing vendored behavior.

For other code, consult neighboring modules and unit tests before deciding on a pattern. Rust logging uses `tracing`, and production code must not introduce `unwrap()`; see the universal conventions in `AGENTS.md` for exceptions and platform rules. There is no project-wide database convention established by the generated scaffold.

## Space sidebar color identity

`src/client/shell/space_colors.rs` resolves sidebar colors from the endpoint ID and workspace ID. Space and Agent entries on the same endpoint must use the same normal background for the same workspace, including when Agent rows omit the workspace token. The assignment must not depend on labels, sorting, grouping, scrolling or Agent count; it is client presentation and must not extend a published endpoint codec or session snapshot. Different endpoints are separate ID namespaces, although a finite palette can repeat.

Desktop theme policy and background belong to the client. The policy is Auto or Fixed. New installations start in Auto and existing files without `[theme] mode` retain `auto_switch` (false by default). Treat the legacy `mode = "transparent"` as Fixed with transparency on unless explicitly overridden. The `transparent` boolean applies to both policies. Respect explicit sidebar colors. Keep popups readable. In solid mode project default pane foreground and background onto the client theme during composition. Preserve explicit indexed and RGB colors, selection, text attributes, graphics and the server frame. In transparent mode leave terminal defaults to the host. Check full and retained rendering against the same content. Never let a blank server frame obscure an empty workspace action.

Preview mode, manual name, dark and light names, and transparency without writing the file. Only an explicit action changes transparency. Preserve independent choices when moving between controls. On Esc, resolve the last saved or reloaded configuration against the latest host colors. A host report during preview must never become the rollback configuration. Check `src/client/shell/tests/input.rs` and `chrome_context.rs` for these cases.

`[ui.sidebar] auto_space_colors` defaults to `true`. With it disabled, preserve the original focus and navigation backgrounds. With it enabled, tint the whole desktop Space or Agent entry, strengthen the tint and add a thin gutter marker for selection, and emphasize only the hovered entry. Preserve text, modifiers, status semantics and stale-endpoint cues. Against known RGB backgrounds preserve legible colors and adjust deficient ones toward black or white. Target 4.5:1 for labels and 3:1 for status icons and selection markers. Compact and expanded views must agree. Mobile is separate. Cover both modes in `src/client/shell/tests/space_colors.rs`, `endpoints.rs` and `workspace_navigation.rs`. Avoid I/O and per-cell allocation. Profile any added work in scaled render paths.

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
| Codex returns to idle with background terminals still active | Use the normal foreground completion transition. A background count or empty prompt alone proves neither a question nor completion. |
| Detection rules reload during a verified continuous Codex foreground job | Invalidate cached screen and question observations. Preserve unread `completion_seq` and any working transition so reload cannot consume or duplicate the next completion. |
| Foreground PID, start token, terminal job, authority or session continuity cannot be verified | Fall back to normal acquisition. Never transfer a previous owner's completion to a replacement. |

### 5. Good / base / bad cases

- Good: a running agent has `agent_status: "working"` and `pending_question: true`; the Agent dot signals ask while its status label remains working.
- Base: an ordinary queued message or a vanished question has no `pending_question` field and uses the normal lifecycle indicator.
- Bad: infer a question from the optional title or historical scrollback, or change `agent_status` to blocked solely to color the dot.

### 6. Tests required

Exercise both detector loops with a disposable PTY. Compare the same process before and after `herdr server reload-agent-manifests` while idle with unread completion and while working. Check that `working → idle` produces one completion, that replaying an idle screen adds none and that a replacement inherits none. Inspect the sequence before attributing an empty indicator to detection, since a client that presented the result can already have acknowledged it.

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

Apply when changing Space creation, restore, failed Pane move recovery, terminal contexts or native Files. Space IDs can recur in independent sessions.

### 2. Signatures

- `WorkspaceSnapshot.state_nonce: Option<[u64; 2]>` is optional persisted JSON. `WorkspaceStateIdentity::new(id, saved)` derives a key once from the session data directory, Space ID and saved or fresh nonce.
- `TerminalInstanceContext.workspace_key: Option<String>` is optional JSON. Native pins use the 64 lowercase hexadecimal Space key. Store one UTF-8 JSON string per absolute directory in `config::state_dir()/workspace/pins/pin-<key>.json` using a private temporary file and atomic replacement. Limit encoded state to 65536 bytes.
- Validate the root token, target and saved pin before applying `Action::LocalPin`. Reject stale changes with `Folder changed`.

### 3. Contracts

Preserve the nonce on recovery of the same Space, including a failed move that recreates the source. Read the latest host revision before applying input. Native Files and Git follow the current client's focused Pane cwd unless pinned. Moving a Tab with a focused second split must preserve that choice. The plugin context still uses its unzoomed first Pane. Keep file and Git work off the host and rendering path. Invalidate pending work on context, root or expansion changes. Acknowledge only after drawing the new visible context.

### 4. Validation and errors

Missing identity disables pins. Missing cwd without a pin shows no directory. An inaccessible pin reports a directory error and allows unpinning. Unavailable Git leaves the tree usable. Hidden panels schedule no scans. Bounded scans expose truncation and never expand symlinks.

### 5. Good, base and bad cases

A restored Space keeps its pin when reordered. A legacy snapshot receives a fresh identity. A different session with the same short ID must never acquire that pin.

### 6. Tests

Run the `workspace_state_key` and `api_pane_move_recovery_restores_removed_source_workspace` tests for identity changes. Exercise Unicode paths, stale tokens and provider separation with `workspace_files_local_pin` and `workspace_files_local_provider`.

### 7. Wrong vs correct

Keying a pin by `w1` can mix sessions. Use the host-provided opaque key and ignore the prior scan whenever its generation differs.

### Local desktop activity bar

The client places the dock between the native sidebar and terminal. The width of `ClientShellLayout.activity` comes from the existing sidebar allocation and is persisted as an optional `activity_width` clamped to 4–7 columns. When both panels are collapsed, a capability change may resize the terminal. Keep the render and hit rectangles of vertical HERDR and WORKSPACE labels in sync. Reserve the bottom menu before assigning labels. Use the full-width + for workspace creation only when the activity menu is present. Local terminal host capability and mouse capture are prerequisites. Preserve native compact navigation during keyboard workspace selection, hidden mode and mobile geometry. Render and hit-test buttons against the same rectangle after overlay routing. The first two buttons toggle independent panels. Closing HERDR releases plugin input and returns to the current terminal, including from prefix or copy mode. Retain WORKSPACE visibility and cancel pending plugin autofocus. Native Files uses the same single-row toolbar layout for rendering and mouse targets. Only the active view has a filled label. The diamond shows the current pin state.

When changing sidebar width or collapse state, capture the old dock rectangle before mutation. A changed origin requires a graphics transition and input release. A size change additionally invalidates the acknowledged plugin frame. Drag width is measured from the dock's left edge. Cover these transitions with the `activity_bar_` tests and `dock_resize_hides_stale_kitty_placements_and_restores_main_images`.

### Workspace search surface

The native browser exposes a Search tab inside WORKSPACE when the target supports search or a limited fallback. Keep queries in memory and discard stale responses on directory or connection changes. Exercise `remote_workspace_hidden_probe_enables_first_search_without_enumerating_files` and `activity_search_switches_in_place_without_leaking_queries_to_the_console`.

For local connections, auto selection prefers installed panels and otherwise uses native Files when advertised. `HERDR_WORKSPACE_PROVIDER=native` or `plugin` selects the provider for one launch. A plugin surface opens the first listed entry without assigning behavior based on its ID. Keep the native Search tab hidden during plugin ownership. Close a late instance if the panel was hidden during Open.

### Desktop frame geometry

When framing a local desktop, use `ClientShellLayout.content` for menu and toast bounds. Keep the frame inset stable when keyboard navigation temporarily replaces the activity rail. Pane and plugin rectangles already include the inset. Subtract it when converting an absolute drag column to a sidebar width. A change in local host availability can resize the pane even when the dock is closed. An oversized retained surface must fall back to clipped composition until the resized surface arrives. Exercise `activity_bar_controls_left_panels_and_returns_focus_to_console` and `dock_retained_pane_patch_keeps_focused_plugin_cursor`.

## Central file preview

### 1. Scope and trigger

Selecting a file in the native browser opens the active Editor Pane or the central reader while the dock retains keyboard focus. Keep the terminal PTY, Pane graph and modal priority intact.

### 2. Signatures

`load_workspace(root: &Path, relative: &Path)` reads local data on a worker. SSH text comes from a server response. Keep optional frame fields in the published codec. Plugin frames cannot initiate filesystem reads.

### 3. Contracts

Keep at most one current read and one queued selection. Drop pending results on replacement or close. Compose Kitty previews in their own cache using ID `0x20000000`. Occlude underlying terminal images and clip around higher overlays.

### 4. Validation and errors

Reject absolute and parent-relative selections. Require regular files and bound local reads to 16 MiB. Reject binary data, unsupported controls and text over 2 MiB. Bound PNG and JPEG to 8,388,608 pixels and 16,384 per axis. Show decoding errors in the reader. Use a cached Unicode half-block thumbnail when Kitty placement or measured cell geometry is unavailable. Prefer `files.image.chunk.v1` for SSH Workspace PNG/JPEG selections. Query::ImageChunk { path, offset } returns Data::ImageChunk { base64, total, offset, modified }. Retain the single-reply `files.image.v1` fallback. Limit each encoded block to 508 KiB (381 KiB raw) and total input to 10 MiB for chunked reads. Validate the requested path, offset, remaining length, stable total and modification time when available before appending. Reject oversize files before payload reads. Discard partial bytes on selection changes. Show loading, percentage and decoding states, and decode image pixels only on the preview worker. Exercise remote_workspace_image_chunks and the full SSH lab probe with a multi-block PNG and an oversized file. Never open a remote selection through a local path.

### 5. Cases

Selecting B after A displays B even if A finishes late. A resize preserves the active selection. A close click consumes both press and release.

### 6. Required tests

Run the `preview_`, `file_preview` and `dock_` tests. Verify focus, stale results and the terminal input path after dismissal.

### 7. Wrong vs correct

Resolve selections under the current browsing root on the machine holding the file. Never interpret a remote path as a local filename.

## Direct SSH workspace files

### 1. Scope

Direct SSH and capable Local endpoints share the Rust browser. In auto mode Local gives registered terminal entries priority. With an empty list or a listing error it uses the native provider when both list and local capabilities are present. HERDR_WORKSPACE_PROVIDER=plugin or native selects the local preference. Do not infer file ownership from the registry slot. Only explicit transfer operations may cross the file boundary. Remote browsing never executes a plugin.

### 2. Signatures

`herdr status [--json]` and `herdr --remote <host> [--session <name>] status [--json]` inspect an existing installation without starting a server. Full reports include the target. Optional `server.capabilities.workspace_files` reports files, preview, git, search and optional image reads. For SSH images, a missing image flag means unknown and an explicit false means disabled. Report thumbnails as limited unless pixel graphics are confirmed. The additive extensions tree combines target facts with client constraints using extension_capabilities. Preserve unknown, disabled, unavailable, limited and available separately. Do not execute plugins, start a service or infer terminal graphics from text preview. Intermediaries block direct graphics. Use Kitty graphics protocol evidence for inline preview on unfamiliar direct terminals. An optional one-pixel query has a 750 ms deadline and never blocks startup. Require the matching response ID and measured cell geometry. Discard late replies without extending the deadline. Keep the shared-file transport restricted independently. Test Kitty as the reference with scripts/kitty-graphics-probe.py and inspect placement and deletion. No terminal-specific version list is needed for inline probing.

### 3. Contracts

`src/protocol/files.rs` defines endpoint.files.request.v1 and endpoint.files.response.v1 JSON controls. The welcome advertises files.list.v1, files.read.v1, files.git.v1 and files.search.v1 independently. Request carries boot, id and action. Reply carries id and result. Context resolves the focused Pane on the server. Pin and Fetch require the current connection's root token. Pins are keyed by the server's stable Space identity. The client rejects stale generation, request id and browser revision. Cancel supersedes running work. Keep generation-one core codecs unchanged.

The hidden browser can request Context and tools once without listing files. Keep the editor on a delayed directory snapshot, discard old results and pending actions, and fully reset on connection or focus changes. Negotiate files.local.v1, files.search.options.v1 and files.search.literal.v1 independently. Literal search is target-side, case insensitive, bounded to depth 16, 128 directories, 4096 entries, 1 MiB per file and 16 MiB total. It has fixed exclusions and does not interpret ignore files. Never rescan automatically on a tool error.

Terminal file links use `pane.link.resolve` for hover and `pane.link.activate` for plugin dispatch. For an unclaimed text link send `Action::LinkPreview { params, url }` to the same endpoint advertising `files.link.preview.v1`. Recheck the visible pane, content revision, viewport and exact target before spawning a bounded text read. Return `Payload::Data(Data::Text)` and match the endpoint, generation and request ID. Do not reuse the dock root, change pins, or cancel its worker. Resolve explicit relative paths and recognized filenames on the source server only, using the clicked pane’s current working directory after link validation. Never infer the historical directory from the focused pane or the client process. Reject missing directory evidence, traversal above the root, remote URI authorities and symlinks. Only allow client filesystem images for absolute paths on an actual local launch. Relative images require the source endpoint chunk reader even for Local. A direct SSH launch shares the Local registry slot. Verify stale and substituted links with `terminal_link_preview_rejects_substituted_or_stale_targets` and plugin priority and fallback with `terminal_link_preview_requires_capability_and_unclaimed_target`.

For Markdown terminal links, keep the original URL for server validation. Resolve a decoded heading only after the text reply matches the pending preview. A valid #L31C3 takes priority. A missing heading leaves the text readable. Check heading tests against docs/fork-release.md and skip fenced examples.

Only send `Query::Diff { path, staged }` over the JSON file controls after negotiating `files.git.diff.v1`. Without it keep the existing Read action. The target returns `Data::Diff { lines, truncated, changes }` for one literal path, with porcelain status for the list. Compare the index to HEAD for Staged and the working tree to the index for Changes. Apply the text preview limits after adding headers and markers. Disable external diff and text conversion. An untracked file goes through the same root-relative reader as text. Refresh only an open diff, one request at a time. Discard replies after a selection change and clear a vanished change. Verify both groups of one path with `workspace_diff_distinguishes_index_worktree_and_literal_paths` and fallback with `remote_workspace_diff_tracks_group_and_stops_after_replacement`.

Negotiate files.path.v1 and files.command.v1 before queueing input. Check boot, root, Space, Pane and runtime identity again at delivery. Use the raw selection, quote one argument and reject control characters. A queue receipt does not confirm execution. Actions come only from the user's local configuration and require a separate confirmation to execute. clipboard.image.receipt.v1 distinguishes staging, queueing and an unknown outcome. Recheck the original file and runtime on manual recovery.

files.download.v1, files.upload.v1 and files.stage.v1 are independent of preview. Use one operation per connection with one 8192-byte block in flight. Check ID, offset and final size. Publish only after completion, using a directory handle and no-replace semantics on Linux, macOS and Windows where supported. Expire staged files after one hour or disconnect, with 64 files and 256 MiB per connection. Never replay an unknown commit. The client owns selection, progress display and bounded history. The target owns file I/O and receipts.

Ports bind IPv4 loopback and own only their listeners and SSH children. Workgroup open attaches normally. Explicit restore checks target, session and directories before creating a new tab from a layout allowlist. Never serialize commands, environments or active transfers. Plugin permissions are optional author declarations. CLI confirmation adds no sandbox or remote installation. Missing compatible Herdr remains a connection failure.

### 4. Validation and errors

An unreachable host or missing binary fails the status query without local fallback. A stopped service reports unknown file capabilities. Missing Git, a non-repository folder or missing rg affects only the corresponding action. Reject stale tokens, traversal, links, special files and binary text. Limit each page to 128 entries, text previews to 64 KiB and 4096 lines, and searches to 200 matches. Stop requests on hide and cancel obsolete work.

### 5. Cases

A new endpoint can return a text preview without Python. An older compatible endpoint still shows a passive workspace overview. A delayed response from an earlier folder must not replace the selected file.

### 6. Assertions

Run the workspace_files, remote_workspace, remote_file_preview, remote_search and remote_status tests. Verify that the old endpoint retains terminal input, the new one sends no plugin open command, stale replies are ignored, and status never deploys or starts a service.

### 7. Common error and correction

Direct SSH uses the Local registry slot. Inferring local file access from that slot would read a same-named file on the client. Select the browser by launch mode and supply remote text directly to the reader.

See [Pane Kitty graphics negotiation](pane-graphics.md) for PTY query replies and endpoint capability handling.

See [Direct SSH identity and discovery](remote-ssh.md) for authentication, status and connection reuse.

## Versioned Workspace documents

### 1. Scope
Use the built-in Local or SSH provider for editable files. A text preview, diff, link label or plugin frame alone never authorizes a write.

### 2. Signatures
Negotiate `files.edit.v1` independently over the existing JSON controls. `Action::Edit { token, step }` and `Payload::Edit` use the types in `src/protocol/files/edit.rs`. Keep generation-1 binary codecs unchanged.

### 3. Contracts
Open returns original bytes, path, size, digest and an opaque version. Bind the source to the selected endpoint, boot, pane, provider and root. Begin declares expected version, size and digest. Append accepts ordered blocks up to 8192 bytes. Only Commit may publish. Check the receipt against the operation and expected digest. Result is a lookup requiring current authorization. Ordinary Transfer still uses exclusive creation.

### 4. Validation and errors
Limit complete editable data to 64 KiB. Reject traversal, symbolic links, special files, incomplete reads and lossy decoding. Keep Windows metadata and link restrictions. On Linux and macOS use the file host's actual read/write access. Open without truncating, walk each component without following symlinks, and recheck the directory chain, leaf identity, version and original bytes at commit. Do not infer access from ownership, mode, ACL presence or link count. Write through the original descriptor so other hard links and ACLs survive. A writable parent grants no authority to replace a read-only file.

Serialize cooperating writers. Check the binding and intermediate bytes again before shortening. Flush and verify final content and binding before acknowledging. In-place writes are visible to other readers and cannot exclude non-cooperating writers. A short write, full device or failed sync can leave partial data. Keep the draft and show the failing operation. Never restore a stale copy over another writer or replay an uncertain commit. Keep edits after failed saves, external changes and disconnects. Resolve an uncertain commit before retrying. A server without this capability keeps preview and terminal access.

### 5. Cases
Changing syntax leaves bytes intact. Replacing a file with identical content under another identity invalidates the old version. An unfinished upload must never become an editable document.

### 6. Tests
Exercise `workspace_files::edit`, `remote_workspace_edit`, `reader_tests` and live save, reconnect and conflict scenarios. Compare original and resulting bytes, including BOM and mixed line endings.

### 7. Wrong vs correct
Never reconstruct a save from preview lines. Keep a complete versioned snapshot through explicit confirmation and release it only after a matching receipt or deliberate discard.

## Per-user port forwarding

1. Unix and Windows x86_64 clients use the private local `__ports-manager-v1` process. Neither a session socket nor a remote endpoint carries manager requests. A read-only list can read stopped definitions without spawning it. Keep preview and stable runtime roots separate.
2. Verify the peer UID on both Unix endpoints. On Windows use a local-only named pipe scoped to the user SID and runtime root. Check kernel peer PID, SID and elevation in both directions. Launch the manager from its verified, pinned private copy so replacing the installed package remains possible. Bound individual nonblocking writes to the pipe capacity. Bridge loopback TCP to OpenSSH `-W` with bounded pipes. After client FIN, close SSH stdin and drain stdout through EOF. Guard single ownership with a private directory, lock and socket identity checks. Never unlink an unknown or live socket. A version mismatch must leave existing owners and listeners alone.
3. Negotiate the manager version and instance before framed requests. Bound frame size to 1 MiB. Serialize mutations in the manager. Match ID and revision, reject stale operations, and refresh after a lost response without replaying the action. Keep blocking IPC off the UI thread.
4. Version the private rules document. Validate it before use and replace it atomically. A failed port change preserves the original listener. Changing the destination on the same listening port can interrupt live connections. Never overwrite corrupt or externally replaced rules.
5. Exercise competing launchers, stale records, wrong file types, missing identities, stale actions, lease promotion and cold recovery. Verify that session changes preserve the original listener and that an interrupted manager cannot silently restore listeners.

## Workspace authorization and resource limits

A browsing token belongs to one pane runtime and root. `files.transfer.batch.v1` authorizes a finite ordered chain of approved items. Bind each claim to the original runtime, directory and position. Keep one active transfer per connection. Park its presentation when focus leaves the originating pane. Revocation, root changes and cancellation still stop work. Do not send new actions unless the peer advertised the corresponding method.

Use `files.watch.v1` for bounded directory invalidations. The client has one outstanding request per subscription. Bind replies to the request, connection generation, token and tree. The server owns native handles and limits active workers to 32 and each scope to 128 directories. Workers poll native notifications at 150 ms intervals and answer an idle request within approximately ten seconds. A registration response invalidates the initial listing to close the observation gap. Do not use a repeated full scan as a fallback.

Use platform-owned no-follow operations before publishing a completed ordinary transfer. Review recursive uploads against file identity and content. Keep received names exclusive. Never transfer a platform capability by changing a frozen codec. Exercise the actual client worker and server channel with the opt-in matrix tests and report the transport used.

## Supervised terminals and agent ownership

On Linux x86_64 the private PTY helper must launch from the running server image even after an atomic executable replacement. A path returned by `current_exe()` can carry a deleted suffix, and the original filename can now hold an incompatible build. Use the server’s procfs executable for that private launch only. Keep long-lived integration and plugin paths independent of the server PID. Validate with a disposable named session by replacing its binary while the server is live, then creating a workspace and verifying that its pane runs.

New ordinary terminals default to independent ownership on Linux and Windows x86_64. `HERDR_PTY_SUPERVISOR=0` selects direct ownership. Windows supervision requires the packaged ConPTY tree. Keep installation files replaceable by running surviving hosts independently of that tree. Verify file release before reporting successful batch handoff.

Interactive local startup serializes discovery and transfer under the selected session's `startup.lock`. Compare canonical fork revisions only within the same upstream version. A missing capability, downgrade or blocked preflight preserves the running server. A pending `startup-handoff.pending` record prohibits a second transfer or cold spawn after an uncertain result. Plain SSH and status queries never initiate this operation.

Windows live transfer requires `live_handoff_conpty_v1`, `deferred_handoff_v1`, a ready preflight, independent ConPTY hosts and a verified receiver bundle. Keep the old deferred source-image check. Pin the running source during live coordination, verify each host generation, and require receiver PID and batch agreement before cutover. Cancel failed preparation while the old controller owns the terminals. After commit, check recovery by PID and batch before reporting success. Test with `HERDR_TEST_HANDOFF_IMPORT_FAIL=live_before_ready` in a debug receiver and verify original shell input after refusal.

| Operation | Contract | Failure handling |
| --- | --- | --- |
| `herdr server handoff [--all]` | Release controllers, retain hosts and drain output into a bounded tail. Plain startup reclaims the recorded batch. Keep the hidden SSH live-handoff command immediate. | Preflight every member. Report partial recovery and prohibit replacement on failure. Surface truncated history. |
| `herdr server terminals --all --json` | Query host and snapshot evidence without starting sessions. | A PID alone never establishes ownership. Keep unreachable hosts distinct from snapshots. |
| `agent.background.v1`, `agent.pool.v1`, `agent.attach.v1`, `agent.terminate.v1` | Select a pane for backgrounding, then use its stable terminal ID. Attach requires a workspace ID. Workspace removal ends attached processes and preserves pooled terminals. | Reject stale bindings and conflicting controllers. An old endpoint omits unavailable actions. |
| `agent.takeover.v1` | Send string fields `terminal_id`, `from` and `workspace_id` to the destination in the same user and home. Persist both sides and route callbacks to the lease holder. | Reject mismatched generations and unauthorized endpoints. Roll back before commit, reconcile lost acknowledgments with the holder and block ambiguous cold starts. |

For example, run `herdr --session review agent takeover "$terminal" --from default --workspace w1` while both servers are online. After transfer, stopping default must leave review interactive. Never retry unacknowledged terminal input or infer success from a stale pane ID. Explicit stop revokes recovery eligibility. After an OS reboot, recover supported conversations once from persisted references and retain the time of the last observation. Never resend unfinished work.

Use `tests/pty_supervisor.rs`, `tests/live_handoff.rs`, `tests/windows_supervisor.rs` and the native probes in `scripts/server-lab/handoff_acceptance.*`. Verify single ownership across crashes, PID and TTY continuity where available, detached progress, resize, callbacks, one-time input and a new boot with only the destination conversation restored.

### Immediate live handoff preflight

1. **Scope.** Apply this to immediate server replacement, including SSH setup with `--handoff`. Keep deferred `server handoff` and explicit stop independent.
2. **Signatures.** Advertise `capabilities.live_handoff_preflight_v1` on the JSON API. Query `server.live_handoff_preflight` with empty parameters. Return a standard success result tagged `live_handoff_readiness` with `state` and nullable `reason`. Project only the latter two fields in CLI status. For single-mode sessions new callers use `server.live_handoff_checked` with the existing import parameters so an old server cannot silently ignore a new safety flag.
3. **Contract.** Keep `live_handoff` as platform capability. Project current session readiness separately as `live_handoff_readiness` in server status. A ready observation expires immediately. Recheck the current bindings in every immediate execution method before disconnecting clients, rejecting connections or pausing readers.
4. **Errors.** Missing support, an unavailable probe or an unfamiliar state cannot authorize replacement. Mixed PTY ownership blocks the legacy and checked methods. Pooled terminals and inconsistent bindings block all immediate methods. A failed request must never fall through to SSH stop, even after installation approval.
5. **Cases.** Reuse compatible servers. For a required replacement, allow an explicit attempt only with positive evidence. A 0070 or 0071 sender may advertise live handoff while unable to preflight the session.
6. **Tests.** Exercise CLI protocol negotiation, machine setup with affirmative input, and legacy and checked requests after a topology change. For known blockers verify both client connections, pane identities and Shell I/O survive. Keep successful direct and supervised cases.
7. **Wrong vs correct.** A cached capability bit cannot establish readiness. Query the running server and let the sender validate its own current state again at execution.

### Mixed live handoff on Linux x86_64

1. **Negotiation.** Require both `live_handoff_preflight_v1` and `live_handoff_mixed_v1` plus the exact pair `unknown` and `target_unconfirmed` to attempt `server.live_handoff_mixed`. A legacy mixed block remains a refusal. Never start an importer during status. Verify the actual importer on the same private connection before disconnect, including requested protocol and version, then recheck ownership.
2. **Mapping.** Only private v3 combines supervisor tickets keyed by pane with direct descriptors in filtered manifest order. Reject missing, duplicate or extra entries before activation. Keep v1, v2, deferred recovery and generation 1 endpoint contracts separate.
3. **Ownership.** Roll back preparation failures while the old server still owns the session. After commit may have reached the importer, never reactivate the source. Claim every supervisor before enabling readers. Bind the acknowledgment to the transfer and complete set of pane and child identities. A lost acknowledgment requires independent destination evidence and confirmation of every supervisor generation and owner. Until verified, isolate the old server with persistence disabled and direct PTY copies retained.
4. **Verification.** Exercise `tests/live_handoff/mixed.rs`, CLI and machine setup with old targets, injected partial claims, missing and late acknowledgment, and rollback. Check continuous process identity, single input delivery and reconnection in disposable sessions.

### Linux x86_64 supervised output

1. **Scope.** Use the private supervisor connection for an ordinary supervised terminal. The helper owns the PTY master. UI visibility never controls whether the terminal consumes output.
2. **Negotiation.** Probe `Request::StreamStatus` over a disposable connection. Check owner, generation and PID before `Action::StartStream`. An old helper may close an unknown request. Keep the authenticated controller available for the legacy read path.
3. **Delivery.** The authenticated owner passes the two actor socket endpoints in one descriptor batch. Wait for the final receipt. Only the helper writes output. The server retains ordered input, resize and control. Acknowledge bytes submitted minus unread actor bytes before handling terminal replies.
4. **Failures.** Reject malformed descriptor batches and close received descriptors. Never retry an ambiguous stream start on the live connection. After input closes, drain remaining output before EOF. Do not advance consumption on a frozen stream.
5. **Recovery.** Pause with `Action::StreamPosition { paused: true }` before a buffered transfer. Resume a rolled-back owner without skipping queued bytes. On crash, reclaim from the helper's retained floor. A status query must remain independent of a blocked pump.
6. **Evidence.** Run the `pty_supervisor` and `live_handoff` tests, including partial consumption, backpressure, malformed descriptors and exit with pending input. Compare hidden and visible release output in reverse order. Report helper CPU separately alongside server and client CPU.
7. **Example.** If a helper is suspended, discovery can return `unreachable`. Read the cached ticket and preserve the existing control connection. Sending a synchronous cursor query on that connection can time out and revoke a healthy controller.

## Recovery across connections

- Require both endpoints to advertise `files.transfer.resume.v1`. Gate it to Linux. Keep ordinary no-overwrite transfers usable on other supported platforms. Never reuse a browser token on a new connection. Bind the pending plan to its SSH target, session, original runtime, root, pin and ordered work.
- Store separate private client and server records in the state directory. Require matching ownership, identity, validity interval, offset and SHA-256 prefix before continuing. Allow one unacknowledged chunk. Recheck the open source, its version and bytes. Compare final receipts and publication identity before considering an ambiguous operation complete. Cancellation clears local eligibility even when the other side is offline. Reclaim expired detached state after one hour. Reconnection does not revive Stage.
- Keep unsaved document state independent of transport state. After an explicit Save in the original pane, obtain a current root grant and check the baseline version again. A pending save remains bound to its original generation and token. Resolve a lost final edit receipt through inspection. Never submit the bytes again without a new user action.
- During an interrupted session, private UTF-8 draft recovery is a local operation. Reopen the target with fresh authorization and compare the original version before applying recovery bytes. Do not put document content, credentials or supervisor tickets in logs.
- Record original PID, TTY, variable, observed output, both transfer offsets, publication count and independent file digests. Compare host state with no concurrent Herdr tests. Distinguish endpoint negotiation from standalone matrix coverage.
- For transfer recovery in the isolated Linux lab, use `scripts/server-lab/transfer_recovery.py` with `--window mid`, `between` or `final`. Prove the boundary from the paired records before counting a fault. At the second Open the first item must be complete. A withheld final Finish reply follows remote publication for upload but precedes local publication for download. Check one publication per file, including after reconnect, and verify that the same directory under a different workspace cannot resume the suspended task.

## Windows mixed bracketed paste

1. Scope. Decode only a complete Paste in WindowsInputPump::process_raw_events.
2. Interface. decode_windows_terminal_paste_enters receives clipboard text and an allow_ctrl_lf flag. Keep the all-record decoder first.
3. Contract. The exact Ctrl down, LF down, LF up, Ctrl up sequence in the Windows task design maps to one LF. Preserve the existing CR pair. Disable the new rule for decoded Win32 key records.
4. Errors. Carry unknown, partial and malformed reports unchanged. Never dispatch an Enter key from a paste.
5. Cases. Mixed A + four reports + B becomes a single three-byte paste. A literal matching ESC sequence in this source is indistinguishable from the host encoding. Printable backslash escapes survive.
6. Tests. Run windows_vti and bracketed_paste with mixed UTF-16, idle splits, both marker sources and adjacent pastes. Record live terminal checks separately.
7. Guardrail. Do not strip CSI globally or change the physical keyboard mode.

## Terminal image links and GIF

1. Scope. An unclaimed visible absolute image link belongs to its pane, independent of Files, its pin, selection and transfer queue.
2. Interfaces. Negotiate `files.link.image.chunk.v1` for `Action::LinkImageChunk`. Require `files.image.gif.v1` separately for remote GIF, including `Query::GifChunk` in Files. Keep the old text method and binary codecs unchanged.
3. Contracts. Bind each link block to the source runtime, visible URL, revision, viewport, boot, endpoint generation, request and offset. Use the file host's no-follow reader and the 10 MiB limit. Compare block digests during link reads. Bound decoded animation frames to 256 and retained frame pixels to 64 MiB. Advance visible animations outside render, at most once per 40 ms.
4. Errors. Reject oversized, changed, stale and malformed data. Cancel pending work on replacement and disconnect. A missing capability disables only that request.
5. Cases. A shell link outside the pinned root can open without navigating the tree. A single GIF frame stays static. Hidden animation preserves its remaining delay.
6. Tests. Exercise terminal_link, file_preview_gif and remote_workspace_image_chunks. Check real same-root and different-root clicks, thumbnail output and Kitty output independently.
7. Guardrail. Never read a client path for a remote image, including an SSH connection using the Local slot. Preserve server_graphics_files_allowed.

## Host appearance on focus

On Unix, pair the focus appearance query (CSI ?996n) with a default background query (OSC 11). Account for both in raw input framing, including split replies. Keep explicit scheme reports authoritative over inferred brightness. Refresh the client preview and resolve cancellation against the latest host state. Do not poll or fetch the entire palette on focus. Verify the queries on the outer client separately from injecting replies. Simulated reports cannot establish support in a specific host terminal.

## Foreground Codex session identity on Linux

1. **Scope.** A shared Codex daemon may run SessionStart for many PTYs with the first pane's environment. Linux integration v11 filters managed and detached app-server ancestors. Keep standalone hooks usable.
2. **Interface.** Feed bounded OSC 7577 payloads to `platform::verified_codex_resume(shell_pid, payload)` outside the terminal lock. Only verified results produce the internal `AppEvent::CodexResumeReported { pane_id, session_id }`.
3. **Contract.** Issue a fresh `OSC7577_TOKEN` per Linux PTY. Verify the signed body, timestamp, controlling terminal, session, foreground group and executable. Persist only the canonical conversation UUID. Build `codex resume <id>` through the existing resume planner.
4. **Errors.** Outer None means ignore. Some(None) revokes the Codex reference. Some(Some(id)) selects that conversation. Never log the token, execute supplied argv or change directories based on a report.
5. **Cases.** Accept independent IDs for two terminals sharing a directory. Ignore late hooks after a verified selection or clear. Release ownership on process exit. Loading an old snapshot does not establish verified foreground authority.
6. **Tests.** Cover split and oversized reports, wrong tokens, stale timestamps, process replacement, and selection during backpressure. Verify distinct cold-start argv per terminal and preserve unrelated agent authority.
7. **Guardrail.** Matching pane and callback environment alone can route multiple conversations to one pane. Bind the report to the receiving PTY even when workspaces share a directory or a daemon.

## Panel notes

1. **Scope.** Panel geometry, focus, selection, undo and pending edits belong to the client. Store current G/W/T bodies with the serving session, outside project directories.
2. **Interface.** Negotiate notes.v1 over Files JSON. Do not extend a generation-1 codec. Keep older endpoints usable without this capability.
3. **Contract.** Resolve public scope IDs against the serving runtime. Check both the returned key and the expected version on writes. Bound bodies to 64 KiB. Perform disk I/O outside render, PTY processing and the server event loop. Acknowledge only after atomic replacement.
4. **Failure.** Preserve conflicting drafts. Do not replay uncertain terminal inserts. Restrict insertion to an explicit pane and one control-free line without a submit action. Offer copy for other input.
5. **Cases.** Append transfers and restores to existing text. Validate both versions and UTF-8 boundaries before removing the source of a move. Leave file saves explicit.
6. **Checks.** Exercise separate endpoints, stale replies, reconnect, version conflicts, deletion and recovery in temporary stores. Verify keyboard focus after editing a dirty note.
7. **Identity limit.** A public Tab number is local to one Workspace. Capture the exact source key before TabMoveV1 and require a successful Relocated result with changed=true and a verified destination before transferring persisted T ownership. Keep W in place. Never infer a move from a name, position or matching content. Never replace an occupied destination. Preserve the version and body across a successful migration. Unsynced client drafts stay separate. The independent store retains nonempty orphaned notes in Trash on reconciliation and records the observation time.
8. **Ordering.** Serialize note store operations and confirmed Tab migrations in one FIFO per headless server. Capture identity at admission. A write accepted before a move must run before migration, and a subsequent read must observe its outcome. Keep terminal Insert outside this queue. Limit ordinary requests to 32 including the running job. Reject excess requests with a retryable busy response. Admit confirmed moves independently of that limit.
9. **Lifetime.** While queued or running work remains, reject live handoff and deferred Prepare with notes_busy before disconnecting clients. Preserve the normal Inspect and Cancel checks. Close intake and drain accepted jobs on orderly shutdown. Tab relocation and note persistence are separate operations. Sudden process loss between them can leave the old ownership on disk.
10. **Regression coverage.** Submit write, move and read without awaiting intermediate replies. Race two writes against one version. Verify queue saturation, invalid store byte preservation, subsequent work, shutdown and reopening with temporary stores. Check that a busy handoff keeps clients connected.

## Terminal link editing

- A text preview never supplies editable bytes. Negotiate files.link.edit.v1 with files.edit.v1 over JSON. Preserve generation-one codecs and the existing read-only route. A server-issued preview ticket identifies the checked link and its resolved path on the source pane. Revalidate the source before issuing a document grant. Reject changed paths, pane runtimes and stale endpoints.
- Explicit edit obtains original bytes and a version. Keep the grant separate from the Files browser root. Check the exact granted path and version, validate chunk offsets and verify the final receipt. Retain drafts after uncertain saves and do not replay a commit automatically. Test with another active pane, an external change and an older endpoint.

## Codex integration configuration

- Parse the original and proposed TOML structurally. Edit only the top-level feature flag, respecting dotted, inline, quoted and ordinary tables, comments, profiles and line endings. Preflight the hooks document before modifying the installation. An invalid document or backup failure must leave the original configuration intact.
- Before replacing existing configuration, save exact private backups with exclusive creation. Avoid exposing source contents in diagnostics. Check effective hook configuration and SessionStart registration in addition to script version. Exercise repeated installs, malformed input, concurrent changes and backup failure in temporary directories only.

## Native foreground cursor motion

1. Scope. Local and direct SSH desktops share the client presentation path. Only auto mode with a native, visible, focused pane cursor and motion enabled can interpolate.
2. Entry points. Resolve ownership in `ClientShellState::cursor_motion_owner`. Present through the full frame and retained surface patch paths. Only an active transition contributes a timer deadline.
3. Contract. Keep the logical cursor in the retained frame. A transition changes only host coordinates. Preserve shape and visibility, suppress the transition when the owner or geometry changes and replace the target on new input. Never introduce a protocol field for animation.
4. Errors. On a write failure invalidate the output baseline. On resize hide an in-flight cursor while waiting for fresh geometry. A missing cursor anchors IME to the last logical position. An explicit hidden cursor supplies its own anchor.
5. Cases. One cell goes directly to the target. A multi-cell jump within a stable pane may show intermediate cells for about 40 ms. Changing endpoints with a matching pane ID cancels interpolation.
6. Tests. Exercise `real_composed_pane_selects_motion_and_focus_loss_revokes_it`, `missing_cursor_after_motion_parks_at_logical_target_for_frame_and_patch` and `resize_hides_and_clamps_cursor_while_waiting_for_a_new_frame`. Check emitted coordinates, retained cursor and absence of idle ticks.
7. Avoid sleeping or repainting the terminal for each step. Send only the new host position when a motion deadline expires.

## Connection-local terminal geometry

1. **Scope.** A client placing an editor within a terminal split reserves space without adding a PTY or changing the shared Tab tree. Keep editor contents, tabs and focus client-local.
2. **Signature.** Negotiate the JSON endpoint method `surface.layout.v1` with `{tab_id, revision, cols, rows, panes: [{pane_id, x, y, width, height}]}`. Target the originating connection. Retain generation 1 wire codecs.
3. **Contract.** Use terminal-surface cell coordinates. Supply each visible terminal once or an empty list to restore natural geometry. Only the current controller can change the shared PTY size. Wait for a matching surface and snapshot before enabling the new editor bounds.
4. **Validation.** Reject changed tab, projection revision, surface size or pane set. Reject overlap, terminal rectangles smaller than 4 by 3 and rectangles crossing their natural boundaries. Return `invalid_surface_layout` without changing accepted geometry. When the method is absent reserve space alongside the entire surface and decline unsupported nested targets.
5. **Cases.** For A above B, splitting A leaves B at full width. Closing the last editor restores A. A stale drag after a divider move must never resize the replacement pane.
6. **Tests.** `surface_layout_resizes_one_terminal_and_restores_the_original_tree` exercises server resize and restoration. `surface_layout_waits_for_matching_frame_and_resets_on_last_close` distinguishes a command receipt from accepted geometry. Use `editor_live_` for scoped document reads, staged versus working changes and dirty draft protection.
7. **Wrong vs correct.** Cropping a composed terminal hides cells without resizing its PTY. Apply validated bounds before PTY layout and rendering. Match refresh replies to visible reader identity, document version and source authority, never a display title. Pause when the focused source changes.
