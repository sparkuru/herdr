# Design: automatic Space sidebar colors

## Boundary and data flow

This is client-owned presentation. Derive a stable, distinguishable background from the endpoint and `ClientShellWorkspace.workspace_id`. Reuse the resulting background for that Space and every Agent whose `workspace_id` refers to it, including when the Agent's row has different token styles or omits the workspace token. The local and aggregated remote sidebar paths must use the same assignment. Workspace-name foreground is not an input to the assignment. Do not add server state, protocol fields, session snapshot fields, or dependencies.

Workspace IDs are normally generated as sequential public handles and are saved in session snapshots (`src/workspace.rs`, `src/persist/snapshot.rs`, `src/persist/restore.rs`). Enumerate them through a palette designed to separate common neighboring identities and handle opaque or older-server IDs deterministically. Endpoint IDs scope workspace IDs; finite palettes can still have color collisions, so colors are visual hints rather than globally unique identifiers. A restored legacy session that lacks IDs may acquire new colors when IDs are generated.

The initial 16-color modulo repeated for real IDs in the same sidebar. The revised mapping enumerates 360 hues with golden-angle spacing and verifies perceptual separation for the reported set of IDs; it remains deterministic without promising unique colors for an unlimited number of Spaces.

## Rendering and settings

Apply the same muted hue to every content line of a Space or Agent entry in expanded and compact desktop sidebars, including local and remote endpoints; do not color gaps, headers, tabs, or terminal panes. The mapping is independent of ordering, grouping, Agent count, filtering, and scrolling. Choose theme-appropriate variants, with low-saturation dark backgrounds for dark themes. Preserve foreground colors, text layout, status dots, and stale endpoint cues. Give only the actually selected entry a stronger tint of its own hue; other Agent rows in the same Space retain the exact normal tint.

Enable the feature by default with a client-side `[ui.sidebar]` option, `auto_space_colors = false`, that restores the previous background behavior. Support live config reload and document the option in the unreleased English, Chinese, and Japanese configuration guides, the canonical config reference data, and default config output as appropriate.

Theme colors and user-configured foregrounds are arbitrary; no algorithm can guarantee contrast for every custom foreground without overriding the user's style. Validate representative built-in light and dark themes, preserve explicit styles, and document or use a conservative fallback when the underlying background cannot be reliably inferred.

The reported configuration combines a light theme's dark foregrounds with a transparent sidebar on a dark terminal. The latest user direction requires the dark sidebar's actual background with a subtle 8–12% workspace tint rather than light rows. The user explicitly allowed lightening only selected text if necessary for contrast; do not alter unselected text or status dots. Retain safe, readable behavior for genuinely light terminal backgrounds. For transparent sidebars use the reported host background RGB; if unavailable or stale after an appearance change, retain existing row styles instead of guessing. A live appearance report must update that choice. In a character-cell terminal, draw the thinnest practical workspace-colored marker in the existing leading gutter of the selected entry rather than assuming absolute pixel control or shifting text.

## Cost and compatibility

Color resolution belongs to client-side snapshot/state projection or sidebar entry preparation and must not inspect terminal state, allocate per cell, perform I/O during rendering, or alter retained-render early exits. Reuse each Space's resolved color for all of its rows and Agents. Compare `just bench-render-scale` before and after at fixed geometry, with one and at least fifteen panes/workspaces, and record both client and server results. Existing endpoint codecs and JSON methods remain unchanged; the opt-out is client config, not a server feature.

## Expected files

- `src/client/shell/sidebar.rs`, `agent_sidebar.rs`, `endpoint_sidebar.rs`, and `endpoint_agents.rs`: integrate matching backgrounds and focus behavior for local and multi-endpoint desktop views.
- A small client sidebar color helper/module and associated existing client-shell test modules: deterministic identity mapping, theme behavior, and regression coverage.
- `src/config/sidebar.rs`, `src/client/shell/config.rs`, and `src/main.rs`: configuration default, live reload, and documented default.
- `docs/next/website/src/content/docs/{configuration.mdx,zh-cn/configuration.mdx,ja/configuration.mdx}` and `docs/next/website/src/data/config-reference.json`: unreleased user-facing guidance and config reference.

This file list is an implementation boundary, not a requirement to change every named file when existing helpers already cover it.
