# Desktop sidebar acceptance

The controller used the working tree based on 946a5a21. Catrice bar1227-ui implemented the desktop changes, bar1227-lab maintained the isolated UI probe and docs, and bar1227-review performed independent review. All used Codex CLI gpt-6.3-astra medium. The controller verified results on lab-aio (hack4fun), Linux x86_64 Hako snapshot yUqzoCtW under /opt. Rust files were compared by SHA-256 after remote formatting.

## Interaction

534 client shell tests passed. All 19 cases in scripts/server-lab/organization.py passed with cleanup stopped. The final preview and the binary for those cases share SHA-256 `bfb1ff577164e8a2289ebfca3417d2e09ec0039d82447f5c2a8c2895fd98da55`.

- Reviewed terminal frames for baseline, folded and unfolded hidden groups, pointer enter and leave, dragging outside, highlight, cancel, first background arrival and return. Hidden groups appear beneath the ordinary list and Space creation button. Empty background occupies one line. The single local target has no redundant host suffix.
- At 45 rows the two Agent drop targets use available space, with separate ruled headings and a gap. Tests check cue style, item name, destination position, cancellation and terminal identity. At smaller sizes the layout reduces padding and cue text to fit. A two-line body can use both lines to expose an expanded hidden item.
- Verified second-item cancellation and hiding, double-click focus, independent agent and workspace restore, compact navigation, right-click menus, divider adjustment, Tab, Agent and Alt-Pane moves. Tests use a private tmux with SGR mouse events. A parent terminal may intercept mouse modifiers or fail to forward motion.
- Local preview on apne3-ops-bastion-04 reports 0.9.5. Native remote status reported running 0060 (0.9.5-sparkuru-patch-v0.6.0-0060), generation 1, protocol 22, Files, plain text, highlighting, Git, search and color thumbnails, Kitty graphics unconfirmed. Local and remote repo/plain samples were present with staged, unstaged and untracked repo changes. No plugin, running default session or installed executable was replaced.

## Scaling

At 120 × 40, median client composition times in microseconds were 418 → 447 for 1 → 15 background workspaces and 457 → 459 for active panes. The previous build measured 406 → 423 and 447 → 449. These are shared-host observations. Seven render profiles passed directly. The default filesystem lacks the required source retention. The same optimized executable passed the remaining native file profile on private Btrfs, measuring 965 → 1045 µs with retention enabled.

## Final checks

Implementation 8bee4e28. The first full run observed a plain carriage return in live_handoff_preserves_modify_other_keys_for_client_input. The unmodified test passed alone and during the subsequent full just check. The cause of that transient failure was not established. Final result was 4737 passed, 21 skipped, with formatting, Clippy, maintenance, UI architecture, integration assets, Windows cross lint and docs checks passing. No Windows runtime test. The local default session was stopped at final inspection.
