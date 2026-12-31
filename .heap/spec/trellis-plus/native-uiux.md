# Herdr desktop controls and mouse interaction

## Scope and references

Apply this contract to new desktop client controls and to native Workspace on local and SSH connections. Use the top tab strip in `src/client/shell/tabs.rs`, the Spaces add button, and the menu in `src/client/shell/overlays.rs` as visual references. The [annotated baseline](../../tasks/archive/2026-12/12-15-native-uiux/reference.png) identifies the original mismatches. If this task moves, keep the reference valid or replace it with an equivalent stable illustration.

## Visual states

| Role | Appearance and behavior |
| --- | --- |
| Selected tab or open activity | Fill the padded hit area with `palette.accent`, use `accent_foreground()` and bold text. Omit decorative brackets. HERDR can remain open alongside WORKSPACE, including its Search tab. |
| Terminal links | Ctrl-hover and Ctrl-click use the same path boundaries. Standalone preview must work with the dock hidden, retain source syntax coloring and mark the requested line and column. Consume preview input and return to the terminal on Esc. |
| Code preview | Cache source byte ranges once per text selection. Map colors through tab expansion and grapheme wrapping, retaining search anchors and plain text fallback. |
| Git preview | Keep the staged flag with the path. Use green for additions and red for deletions. Keep the current view on unchanged refreshes. Support both bracket keys and the corresponding footer clicks for hunk navigation. |
| Files Git marks | Hover highlights the status cell and shows View diff without changing the list geometry. With files.git.diff.v1, use the two porcelain columns for staged and unstaged previews and both question marks for the untracked file. Clicking the filename still opens the file. |
| Native Workspace | Share the sidebar background and retain the divider. Show Git and enable its hit area only for a confirmed work tree. Recheck on directory changes and manual refresh. |
| Ordinary control | Use readable theme text on the host surface. Keep borders for panels and prominent standalone actions. |
| Hover | Give transient feedback within the hit area. Preserve selection and restore it on exit. Do not activate on hover. |
| Focus | Route typing only to the focused surface. Selection persists when the user returns to the terminal. Preserve text editing and navigation keys. |
| Unavailable | Omit inapplicable actions or mute disabled controls. Explain missing capabilities in existing notices. Keep unrelated controls usable. |

Measure in terminal cells. Derive hit rectangles and drawing from one layout. Keep padding clickable. Shorten labels at narrow widths and avoid overlapping actions. Never allow a truncated confirmation to conceal its destination or command. Keep painting free of I/O, snapshot construction and mutations of runtime state.

## Input contracts

- Keep direct click targets for tabs, search options, progress and frequently used navigation. Place object actions in context menus and root actions beside the folder name. Prefer verb labels. Retain existing bindings as secondary access without a persistent strip of key legends.
- Route native dock mouse events through `ClientShellState::handle_dock_mouse` to `RemoteBrowser::input`. Use surface-relative cell coordinates. Native leave and outside presses use an out-of-bounds cell internally. Never forward this marker to a PTY. Respect application mouse reporting and right-click passthrough.
- Use shell menu border, theme and selection conventions. Fit the menu within the surface. Support click, arrows, Enter, Esc and outside dismissal. Consume the dismissing press and release. Restore the invoking focus unless an action opens its own prompt.
- Capture the actual target on right down, without invoking left-click activation. Revalidate identity and capability before dispatch. Keep menus, hover and focus client-local. Reuse the existing action and validation for both mouse and keyboard.

- Use the shared native context menu renderer for the full reader, split editors, Notes, sidebar, tabs, workspace browser, transfer history and Ports. Anchor at the pointer, clamp to the owning surface, keep separators inert and preserve checks, shortcuts and submenu markers when room allows. Group by object, movement, details, notes and visibility as applicable. Keep close and destructive commands apart from routine actions. Do not wrap keyboard selection from the first action to the last. Keep large destination lists virtualized.

## Acceptance matrix

| Exercise | Required result |
| --- | --- |
| Select A, right-click B, choose Download | Only B enters the destination prompt. No preview, expansion or overwrite. |
| Change root, endpoint, pane or receipt before choosing | Dismiss or report a stale target. Never apply to a replacement at the same row. |
| Right-click a directory, root or empty space | Directory upload and root upload have distinct destinations. Empty space cannot reuse the previous file. |
| Review a batch or history item | Distinguish temporary staging from upload. Expose cancel scope. Never replay a result with unknown completion. |
| Insert a path or favorite command | Insert without submitting. Require a separate explicit decision to execute after full preview. |
| Open the menu near an edge and dismiss over a pane | Keep visible rows hittable. Neither press nor release reaches the pane. |
| Compare local and SSH, Git and plain directories, narrow and wide layouts | Match controls where supported. Preserve plugin selection, terminal focus and capability fallback. |

Exercise `just test-one context_menu`, `just test-one activity_bar` and `just test-one remote_workspace_transfer` as applicable. Compare before and after frames, including a dark or transparent sidebar and a light theme. Record untested environments. When widening pane-scaled work, follow the render benchmark policy in AGENTS.md.

## Sidebar

Center spaces and agents. Hovering the agent heading reveals the current order, grouped or priority. Hide either hint on leave. Preserve custom view names. Keep animation client-local. Visible agent effects continue through terminal focus loss in full frames and retained patches. Overlays and reduced motion still suppress animation. Reserve the selection gutter and preserve all text and foreground styles. Use only spare cells for decorative glyphs. Running may tint the second line and Ask may tint both lines. Sample the host background for transparent themes and use muted theme ink when RGB blending is unavailable. Compare retained patches with full frames through the complete question cycle and fade. On a visible transition to Done, contract the wave, sweep both rows, then settle a two-line check after 20 client ticks. Re-entry and reduced motion go directly to the static check. Use EndpointAgentPresentation completion acknowledgement to clear the watermark. Restore the idle icon immediately on acknowledgement. Keep the settled check on the original row background without tile highlights. Respect reduced motion and never change the underlying status or sort when showing a pending question.

## Desktop tabs, add controls and launcher

- Match inactive shell tab hover to Files/Git with `active_row_bg`, theme text and bold weight across the padded hit area. A selected tab retains its accent. Hover must work with automatic Space colors disabled. Leaving restores the prior style without a focus change.
- Use `render_add_button` for both desktop + controls. Reserve one row and center the glyph. Keep the Spaces footer clickable across its width and the tab action within the tab strip. Local and multi-endpoint lists must reclaim the two former border rows.
- Center three ASCII periods horizontally on the activity launcher. Limit hover fill to the glyphs. U+2630 has inconsistent cell width and font fallback in the observed terminals. Keep the full launcher hit area, menu attention state and resize divider separate. Verify at the minimum activity width and after dragging the divider.

## Files and Transfers

- Keep empty-folder feedback next to the directory. Place empty-root feedback in the tree. Notices must leave the Transfers control usable.
- Label menu actions consistently without numeric prefixes. Preserve keyboard access. Right-click an item for direct actions or use the root menu's Paths submenu with an explicit target. Reject stale selections.
- Start with Transfers collapsed. Expand below Files, drag the horizontal divider, and keep both surfaces interactive. Fall back to a single view when space is insufficient. Capture tree presses separately from divider presses. A divider drag resizes. A tree drag highlights the Transfers body, excluding footer controls. Outside, synthetic or resized releases cannot add items. Only release inside the visible target adds marked files or the dragged row to the pending list. Keep that list separate from approved jobs and task history. Download opens review. Back preserves the list, Clear discards it, and a changed root invalidates it. Verify remote_workspace_drag, native_transfer and remote_workspace_transfer_pending_downloads.
- Share button geometry between rendering, hover and activation. Hover changes presentation only and must never authorize or invalidate a confirmation.
- When Transfers is the only footer action, center the label on one row like the Spaces add control. Use overlay1 at rest and bold theme text on active_row_bg across the whole row on hover. Both edges must open the same panel. Use Tasks or List when space is tight. During a transfer, restrict Cancel to its visible label and keep progress text passive.

## Global menu and current server

- Keep five actions in order: settings, keybinds, reload-config, shutdown, detach. Separate the last two from configuration with a non-selectable rule. Keep the integration badge on settings. Keep Ports on the activity rail and the unclaimed prefix+f route.
- Show the host, session and process impact before stopping a server. Start on Cancel. Require a visible explicit Shutdown choice and invalidate stale targets. Detach only disconnects the client. Exercise both keyboard and mouse, short windows, a second live session and a separate Ports listener.

## Independent Ports sidebar

- Reserve space between WORKSPACE and the terminal only while PORTS is visible. Keep the no-plugin startup geometry, bottom menu and unclaimed prefix+f route. Restore preferred width after a compact resize. Use the same rectangles for painting, hit testing, dragging and cursor exclusion.
- Count all visible-scope rules, including failed, stopped and CLI entries. Show the group total as `lab-aio (3)` even when collapsed. Show active connections separately on the right of each mapping, omitting zero. Green means a local listener. Preserve textual failure details and a distinct stopped marker.
- Selection shows the address and status. Put actions in grouped context menus. Form dismissal preserves the sidebar. Clicking back into the terminal restores input. Test coexisting panels, resize, retained patches and stale menu actions.
- Let the outer layout draw the only right divider. Highlight each of +, ... and x independently using its click rectangle and clear the highlight on exit or focus loss. Keep the empty action clickable and distinct from a failed list read.
- Keep the list in the sidebar. Center add and edit dialogs in the available client area with the Settings panel background and accent border. Use bold text labels beside independently highlighted inputs. Separate fields with a blank row when space permits. Give the local address and remote service distinct colors and captions. Use placeholders for missing values and show the route only when valid. Keep the group action scoped to its host.
- Use SSH host, Remote port and Local port in visual and Tab order. Focus the host when blank, otherwise the remote port. Show Same as remote while blank and the effective port in the route and keep Identity under Advanced. Preserve the draft on failure, place validation near the field and keep polling errors out of the form. Check resize, dismissal, cursor placement and mouse isolation on compact and full desktops.
- Embedded Panel footer Edit and active live-preview language controls use the accent foreground at rest and the active hover background under the pointer. Restore the previous style on exit without changing draft, menu state or standalone reader behavior.

## Native Search

- Keep HERDR, WORKSPACE and PORTS in that order above the bottom menu. Reserve rows for compact controls before expanding labels. Ports works independently of the Workspace plugin. Inside the native Workspace toolbar use Files, Search, Git in that order. Omit Git outside repositories and keep Search in the same position. Hide unsupported actions. Reuse the same rectangles for hover, clicks and rendering.
- Switching tabs preserves the tree, marks, pending transfers, query and per-tab scroll anchors. A changed root invalidates old search results. Only Files owns Transfers. Search input must never reach the terminal. Exercise remote_search_tabs_keep_independent_lists_marks_and_background_transfers and activity_search_switches_in_place_without_leaking_queries_to_the_console.

- Use SearchLayout for drawing, option_at for both hover and clicks, and the same input origin and width for TextEditor::viewport and place_cursor. Measure display columns. Reuse ⌕ and leave a cell inside each border when space permits.
- Use zero-based rows inside the Workspace surface. Keep the tabs on row 0. At seven or more rows, give the path row 1 to itself. Draw the rounded upper border on row 2, the input with both sides on row 3 and the lower border on row 4. Neither border moves the caret. Put Clear and the options on row 5.
- At height 7, reserve row 6 for a result or feedback when empty. At height 8 and above, show the summary on row 6 and results from row 7. Reserve the last row for the footer only at height 9 and above. At heights 7 and 8, limited search can show its warning beside Clear in place of unavailable modes.
- Below seven rows keep the compact input on row 1. Show controls on row 2 from height 4 and feedback on row 3 from height 5. Start results immediately after the visible controls and feedback. Keep Aa, ab and .* in equal right-aligned cells. Underline only the two letters of ab. Clearing preserves modes. Show Search... only in the empty field and leave idle results blank.
- Exercise remote_search_resized_headers_keep_mouse_targets_out_of_the_editor and remote_search_placeholder_and_unicode_cursor_follow_the_viewport after changing layout, including narrow widths and a wide character before the cursor.

## Transfer paste targets

Terminal paste events carry text without drop coordinates. Route a paste over the reported Transfers area to upload review. Without coordinates, use focus. A focused Files tree targets its selected directory, falling back to the expanded Transfers panel when no folder is selected. Focused Transfers offers a reviewed upload to Workspace root. In focused Review, append subsequent valid path drops in order to the original destination. Reject invalid or over-limit additions without replacing the pending list (16 files per batch). Require fresh confirmation before reading any local file. Show Review in the draggable divider, label the 256 MiB batch limit explicitly and use the same separated mouse action bar as Transfers. Omit pagination controls. Stage drop remains an explicit one-shot pane action.

For an empty single-file upload prompt, remove terminal separator whitespace and handle quoted or space-escaped paths. Preserve literal apostrophes and backslashes in plain clipboard names, and leave typed input and download destinations literal. A multi-file drop or a second dropped file in Upload opens Review for the same destination. Never concatenate separate dropped paths or start the batch before confirmation. Distinguish local missing sources from remote failures. Exercise remote_workspace_transfer_panel_drop_reviews_root_and_keeps_original_selection.

Show Clear only when transfer history exists. Clear removes finished records from this client, preserves active and queued transfers and never deletes local, remote or staged files.

## Transfer task list and refresh

- Use the same visible task rectangles for rendering and selection. Scroll through current, queued and completed work. Use the same scrolling interaction for batch review. A pending redraw must not turn an old footer click into a different operation.
- Reserve a fixed active block for name, percentage, route, bar and sampled metrics. Shorten paths by grapheme and cell width. Keep the saved basename for renamed downloads. Unknown completion must remain distinct from retriable failure.
- Coalesce successful ordinary uploads by destination on the existing client request lane. Wait for the batch and foreground operations. Preserve selection by path and expanded siblings when re-listing. Discard refresh state on root change. Staging and downloads never trigger this refresh.
- Verify transfer_cells_keep_status_and_graphemes_across_widths, remote_workspace_transfer_list_scroll_and_pointer_select_same_retry_target and remote_workspace_transfer_refresh_preserves_selection_and_expansion.

## Inline paths and mouse-first actions

- Prefer visible English action names and context menus. Do not add shortcut hints to the transfer surface. New actions must be usable by mouse, including narrow wrapped rows. Share geometry for rendering, hover and activation. Keep the title on the draggable separator.
- Keep the file tree above Transfers when space permits. Offer Upload and Download in the same footer. A prompt replaces the task list in that panel. Never draw a second panel below the old list. Only the editor owns input while focused. Render the destination as read-only, scroll local paths by display column and keep validation beside the input. On cancellation restore the previous view. Do not read files in rendering or input code.
- Click Refresh to re-list the root and expanded directories using the existing asynchronous request lane. Keep rows visible until all previously loaded pages of a directory arrive. Reject duplicate refreshes, preserve path anchors, and keep transfer state independent of refresh failures.
- Fold consecutive matching failures by captured root, action and reason. Keep the full error scrollable in Details. Preserve selection when inspecting older entries. Never offer retry for ambiguous completion.
- Exercise transfer_footer_mouse_opens_inline_input_and_refresh_without_losing_history, native_transfer_path_input_owns_prefix_until_dismissed and remote_workspace_transfer_manual_refresh_survives_errors_and_active_uploads.

## Scenario: SSH download review and background transfer

### Scope / trigger
On a client with download support, Files uses the marked selection or the focused item. Keep checkboxes in column zero, leave a gap, then indent disclosure arrows and names. Avoid duplicating Download beside Pin. Right-clicking outside the selection targets only that row.

### Signatures
Negotiate files.download.manifest.v1 alongside files.download.v1. Query::DownloadManifest { paths } returns Data::DownloadManifest { items } with workspace-relative path, dir and size in bytes. Older servers keep the literal single-file destination prompt.

### Contracts
Freeze roots and request revision before review. Display top-level sizes and the editable client cwd. Only approval queues BatchDownload { remote, root, relative, dir }. Preserve the common-parent hierarchy, empty directories and non-overwriting writes. Keep the transfer token while hidden and recheck context on reopen.

### Validation and errors
Reject over 128 roots, requests over 16 KiB, manifests over 4096 entries or the endpoint reply budget, links, invalid names and incomplete scans. Surface timeouts in review. Ignore stale replies. Report conflicting names as skipped and retain batch counts beyond history eviction.

### Cases
A folder plus its child counts once. Two selected names a/x and b/x stay distinct. Cancel before approval creates nothing. Changing the original pane root invalidates its queue. Switching focus alone preserves approved batches when the server supports files.transfer.batch.v1.

### Required tests
Run remote_workspace_download and remote_workspace_transfer filters for selection, sizes, cancellation, stale replies, safe creation, hidden queues and summaries. Exercise the full server-lab probe for SSH transfer hashes and reconnect.

### Wrong vs correct
Enumerating only expanded rows loses hidden descendants. Request a bounded server manifest and validate it against the original roots before enabling confirmation.

## Central reader input

- Keep the gutter separator continuous through wraps and below EOF. Only real line starts get numbers. A press in the empty gutter must not copy the last line. Scrolling may bring the final visual row to the middle of the body without inserting any document rows.
- Sample short documents at most once per visual row in the minimap. When the whole document is visible, omit viewport tint and preserve Find markers. Size and drag the scrollbar against the scrollable range, including the available space below EOF. Verify wheel, minimap and scrollbar endpoints after resizing.
- Center the bracketed document path between muted horizontal rules when space permits. Count terminal display columns, keep the filename visible on truncation and reserve the right-side button hit areas first. Use the source root for display only. Keep the original key for syntax detection, draft recovery and save authorization.
- Separate the mode button and save feedback with padding. Keep the exact selection reversed over a subtle background spanning the selected visual rows, including selected blank lines. Preserve the current line, gutter and minimap distinctions. Header actions must remain identifiable without hover.
- Route text mouse presses to the reader. Body clicks place the caret, double clicks select words, gutter drags select whole logical lines and release copies source text. Capture release even across the pane edge. Exclude gutters, soft wraps and decorations. Keep image handling separate.
- Keep Find inside the reader. Ctrl+F, Ctrl+H and Ctrl+G require reader focus. Esc unwinds temporary controls and selection before closing. A dirty document requires Save, Discard or Cancel. Never forward a consumed key, paste or mouse release to the terminal.
- Preserve document positions when changing highlighting or resizing. Remove the minimap before crowding the text. Only a complete authorized document may enter Editing. Treat decoding original bytes and converting the save encoding as separate actions.
- Verify reverse drags, Unicode widths, tabs, logical line numbers across wraps, stale save receipts, clipboard failures and terminal focus restoration. Use real native terminal frames as well as document unit tests.

## Built-in Files selection and refresh

Keep marks and the range anchor separate from download authorization. Scope them to the connection, boot, workspace, pane, root and item kind. Wait for a complete listing before pruning absent names. Never mutate an approved queue when the selection changes.

Ctrl-click toggles one item. Shift-click extends a range in visible tree order. A drag to the original Unix CLI inserts absolute paths in that order through `files.path.batch.v1`. Quote each argument independently and never add a newline or an agent-specific prefix. Reject a host mismatch. A drag into Transfers retains its own review process.

For `files.upload.tree.v1`, Scan authorizes reading the listed local sources. Only the subsequent confirmation approves the reviewed entries, including empty directories. Reject changed sources and existing targets. Stage stays independent. A lost final receipt is never a reason for automatic retry.

Subscribe to the root and expanded directories while Files is visible. Coalesce notifications, preserve scroll and marks, and stop obsolete subscriptions on hide, collapse, focus changes and disconnect. Keep manual refresh available. Verify with the lab workbench, continuity and profile scripts, including both directions of A → B → A and a real root change.

## Local file copies

1. Scope. Only the native local Files provider handles a file drop or an internal Copy and Paste. Ordinary pane input, editor pastes, Search, plugin panels and Transfers retain their routes.
2. Interfaces. Scope binds generation, boot, workspace, pane, root, pin and token. Sources captures a batch and Review prepares the absolute destination. Confirmation consumes one review.
3. Contract. Check the live context again before starting a background job. Preserve the source and publish each regular file exclusively. Keep source identity handles and check the destination directory by identity.
4. Errors. A stale confirmation does no work. A name collision, cancellation or access failure stops the batch and reports completed names. Preserve earlier copies.
5. Cases. A quoted local path with a space can enter review while Files has focus. The same text pasted into the terminal cannot write a file.
6. Tests. Exercise workspace_local_copy, pane changes, cancellation, replacement, a late collision and refresh with and without watch events.
7. Guardrail. Route a completed directory through the existing invalidation path. Do not clear unrelated selections or turn a remote drop into a local operation.

## Organizing running terminals

1. The desktop owns section sizes, collapse state and hidden entries. Hide changes visibility only. Detaching to Background changes server ownership within the session. Closing a Space still ends attached terminals.
2. Route an Agent or an Alt-dragged Pane through `pane.relocate.v1` and a whole Tab through `tab.move.v1`. Append at the destination, select the moved Tab and preserve the terminal cwd. Leave application mouse reporting intact. Reject stale source generations, changed targets, empty drops and foreign endpoints.
3. Show current Space and Tab labels for attached entries. Show the last attached names for Background. Resolve short IDs in the source session only. Preserve full IDs for mutations, disambiguation and copying.
4. Use `group.takeover.v1` on the local destination for cross-session groups. Check the selected source server at reservation time. Carry a background-only constraint through selection to reservation. Preserve independent pool members and reconcile a partial transfer as a group before accepting input.
5. Use confirmed pane mappings for hidden entries and full terminal identities across sessions. Merge changes from open clients. A failure to save presentation preferences after a successful move must never repeat a takeover.
6. Exercise `movement_`, `sidebar_sections`, `preferences::migration`, `handoff_takeover_group`, and the isolated organization probes in `scripts/server-lab`. Check both focused cwd and a pinned root when different splits belong to different repositories.

## Desktop sidebar hierarchy

- Keep spaces and agents open even when empty or previously saved as collapsed. Center their plain lowercase titles. Show totals beside the title on hover. Shift the title only as needed to keep the count and sort action readable. Count hidden entries and exclude background terminals. Center the agents title, total and grouped or priority action together on hover. Compact the sort label first when space is limited. Open the pool from the agents heading context menu. Keep the main divider visible, highlight on hover and drag, and reset its position on double-click.
- Reserve room for creation even with a full list. Place + immediately after the last visible Workspace or machine, including its detail rows. Start at the list origin if empty. Keep the hidden group anchored independently at the bottom of each section. Omit empty groups and fold new groups to one line. Remember explicit choices. Cap height and scroll independently. Use actual entry heights and preserve branch, color and pending question cues. Double-click restores and focuses an entry. Single click leaves it hidden.
- Give hidden, background and their temporary drop targets the same rounded frame inset one column on each side. Anchor the bottom edge and keep the arrow, title and count in the same columns across expansion and collapse. Highlight the frame and title together without changing entry colors. Animate manual transitions by rows over about 120 ms. Honor reduced motion, use current geometry for hit testing and stop scheduling frames at rest.
- Reclaim every row of the empty closed background drawer. Allow explicit opening from agents, resize, reset and dismissal even with zero members. Show an actionable hint when expanded and empty. Expand on a confirmed transition from empty to populated. Keep a counted row when populated and collapsed. Hide on confirmed removal of the last member. A failed refresh cannot establish an empty pool.
- Use the Transfers drop cue with the dragged name below the action. Show temporary targets only during a drag and highlight the actual release rectangle. Keep workspace destinations in place. Cancel on Escape, stale identity or release outside valid targets.
- Check the resting view, hover, pressed, dragging outside, highlighted, cancelled and committed frames separately. Exercise a short viewport and a second drop into an existing subgroup.

## Desktop settings

Keep the section controls, option hit areas and footer usable together in a short terminal. Derive hit targets from the painted geometry and clear hidden targets. A pointer hover must not change the draft. Keep the theme list near the last browsed name when focus returns to a mode or transparency control. Distinguish saved choices, preview and keyboard focus.

Keep appearance, indicator, sound and notification edits in a client draft across section changes. Apply writes changed fields together. Cancel restores the latest loaded settings. Failed saves must leave the draft available for correction. Auditioning a sound requires a deliberate user action. Installing integrations affects the selected endpoint and remains separate from saving local preferences. Check missing capabilities, small windows, mouse and keyboard input, and a real SSH client.

Use the same theme grid for painting, hit testing, scrolling and keyboard navigation. Keep card colors legible under selection. Hover changes only the miniature preview. Scrolling moves the viewport independently of the draft. A click previews the chosen theme on the desktop, while a double click on that same card applies the settings. Keep the Auto editing slot distinct from the host's current appearance. Check the last card, the close target and the footer at wide and compact sizes.

Use the same close target and footer across Settings sections. On wide screens, place the draft state beside the right-aligned actions. Keep Install distinct from Apply. In Theme, use the filled segment for the current value and mark keyboard focus on the row label. Check that both segment columns align. Keep preview and audition controls accessible when stacked on compact screens.

For grouped Settings controls, use thin rounded borders and centered bracketed titles. Paint only visible edges when the gallery scrolls. Derive mouse targets from the content rectangle and keep borders out of hit areas. On smaller terminals, give the controls and their previews priority over decoration.

## Pane menu and notes panel

- Reserve one separator row next to the main tab bar when at least five terminal rows can remain. Use the same layout for initial size, mouse hits and graphics. Toggling Notes must not change terminal height.
- Left-click toggles the last Notes scope. Keep G/W/T and actions on one row, with compact overflow and one Save/Saving…/Saved indicator. Show Ln and Col explicitly. The mode picker has three choices and no filter. Flush scheduled drafts on switch or close, debounce typing for two seconds and keep manual save immediate.
- Focused Notes own selection and the host IME anchor at the rendered caret, including wide glyphs and line numbers. Files copy emits source paths as text only. A fallback paste must match endpoint, connection generation, boot and clipboard generation. Never create attachments or initiate Transfers from Notes paste. Direct SSH occupies the Local registry slot with a remote provider.

- Group actions by purpose. Keep Close pane alone at the bottom after a separator, including when the selection or organization actions change. Derive keyboard selection, scroll, hover and activation from the same visible actions. Skip separators and explain the configured right-click modifier.
- Reserve actual terminal cells for the client Panel. A hidden or clipped panel cannot claim input. Dismissing a note editor with Esc gives typing back to the terminal without discarding its text. Preserve the file editor's confirmation when closing a dirty file.
- Keep one view per G/W/T scope on the active endpoint. Splitting or merging changes presentation only. Verify scope changes, overflow at narrow widths and terminal resize on collapse. A Markdown view changes presentation only. Keep unrenderable text and the active line available as source.
- Within each group, keep note slots in Global, Workspace, Tab order after adding, dragging or merging. Keep document tabs in the separate Editor Pane and preserve the selected note identity. The note toolbar × hides a single group with drafts intact. With multiple groups it closes just the targeted split. Verify hover, mouse release, reopened focus and terminal geometry in notes_panel.
- Make the Panel divider visible against the theme and give it dedicated hit cells. Preserve the grab offset, route mouse release to the current capture owner, and leave room for a usable terminal. Provide a single visible Save action for the note editor. Overflow must keep hidden file tabs and editor actions reachable. A confirmed save updates the editor baseline without replacing a newer draft or resetting undo history.
- For initial text link navigation, keep short documents fully visible and retain context around the target in long documents, including at EOF. Use rendered display columns and visual wraps in the minimap. Keep search hits and viewport markings distinct. Bound sampling work independently of total document length. When a scrollable notice displays a diagnostic, keep the title and avoid repeating the same message in the status area.

## Editor Pane

- Give toolbar buttons and tabs distinct resting, active and hover states against the strip. Center glyphs in their hit cells and preserve the active indicator on hover. Keep text editing actions in the document body menu and respect read-only mode. Keep Layout and navigation controls discoverable on narrow headers. A right press opens actions for the captured document without triggering the left-click command. Revalidate the connection and document before acting. Anchor the editing-mode menu above its trigger.
- A motion report without button information can suspend Files drag feedback. Never commit based on that report or its trailing release. Allow a later held drag to resume. Preserve source identity through unchanged directory refreshes and discard changed rows. Repaint when the drop action or destination changes.

- Start in the full reader. Split places the document beside the terminal without launching a process. Keep subsequent opens in the most recently used editor of that client and Tab until its last group closes. Keep the G/W/T Notes panel independent.
- Render a temporary central Editor target during Files drags. An explicit central release opens one group beside the terminal. A central drop in an existing editor reuses that group. Outside that target, insert source paths at the pointer only in editable text. Apply the same rule throughout an editable note body. Ignore read-only or invalid body locations. Keep checked paths in tree order, one per line in a single undo step, without reading or transferring file contents. Activate a matching open document without reloading its draft. Clear drag feedback on cancellation, lost release or focus loss. Reject a stale target without inserting characters. Only an outer drop on the original authorized terminal can send paths to a shell.
- Open checked files in visible tree order when the pressed item was checked. Otherwise open only that item. Pin batch tabs, skip directories and keep the marks on partial failure. Keep Transfers approval independent. Verify the central release with a usable terminal rectangle and the native dock event path in editor_drop_central_release_opens_checked_files_in_order_without_terminal_input.
- Preserve pending writes, undo state, selection and unsaved bytes during layout changes. Protect drafts when a delayed refresh or a tab close races a local edit. Limit image graphics to the selected view when the host has one slot. Keep fallback thumbnails in the others.
