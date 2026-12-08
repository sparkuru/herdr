# Automatically assign colors to spaces

## Goal

Automatically distinguish concurrently open Spaces and their Agents by sidebar background, as requested in the fork's `readme.md`.

## Background

- The [sidebar discussion](https://github.com/herdrdev/herdr/discussions/5426) requests matching sidebar backgrounds for each Space and its Agents.
- The [reference implementation](https://github.com/alstrup/herdr/pull/1) also colors tabs and panes; the user chose sidebar backgrounds only.
- Space and Agent snapshots already share a workspace ID; sidebar display is client presentation state. Existing workspace-name text color is illustrative, not a required color source.
- Existing snapshot and endpoint contracts are published and must remain compatible.

## Requirements

- Give each Space a distinguishable, automatically generated, low-saturation background bound to its identity, without changing the existing name foreground.
- Fill the entire Space entry, including its branch line, and use exactly the same default background for every Agent in that Space.
- Keep the identity-bound background stable when order, grouping, or Agent count changes. Handle endpoint-local IDs independently.
- For the selected entry only, use a more visible background of the same hue; other Agents in the same Space retain their normal background.
- Preserve existing font colors, text layout, status indicators, and readability in normal and selected states. Support the user's dark theme and avoid breaking other themes or connected endpoints.
- Provide a way to disable automatic sidebar coloring and restore the previous backgrounds.
- Keep the user-requested build and test resource limits as editable, overridable defaults at the start of `hako`.
- Latest user direction supersedes the earlier light-background approach: on the dark sidebar, normal Space and Agent entries use the existing dark gray mixed with approximately 8–12% of the assigned workspace hue; section headings and blank areas remain unchanged. The color is a subtle hint, not a bright stripe.
- On pointer hover, gently lighten only the hovered entry. On selection, moderately lighten only the selected entry and add a thin left-side marker in the workspace hue, while leaving the status dots unchanged. Use the closest practical thin marker in a character-cell terminal without shifting existing text or layout.
- Preserve existing text colors except where selected text lacks contrast against the dark selected background: the user explicitly approved lightening only that selected text. All other text, font attributes and status colors remain unchanged.
- When the sidebar delegates its background to the terminal, use the reported terminal background RGB. If the necessary RGB is unavailable or stale after an appearance change, avoid guessing a conflicting background.

## Acceptance criteria

- [x] Dark sidebar entries use subtle 8–12% workspace tints, while section headings and blank areas retain their original backgrounds.
- [x] Entire Space entries, including branch lines, and all unselected Agents of the Space use the same background.
- [x] Reordering, regrouping, or changing the number of Agents does not change the identity-bound colors; endpoint-local identities are handled correctly.
- [x] Hover gently brightens only the pointed-at entry, and only the actually selected entry has a brighter same-hue tint and thin left marker where the gutter is available. Other Agents of that Space retain the normal tint. Character-cell limitation: a marker cannot be drawn when the selected row has no unoccupied left gutter cell, including some compact rows. The user accepted the result after this limitation was reported.
- [x] Existing layout, font attributes, unselected text and all status-dot colors remain unchanged; only selected text may be lightened when necessary for readability.
- [x] Light and dark terminal themes use the known host background; a missing or stale host background does not force a potentially unreadable row background.
- [x] Turning automatic coloring off restores existing sidebar background behavior.
- [x] Tests cover assignment stability, inheritance, supported sidebar views, theme adaptation, and disabled behavior.
- [x] Applicable documentation and render-scaling checks are updated or their limitations are recorded.
- [x] `hako` defaults to 2 CPUs, 4 GiB without extra swap, 256 PIDs, and one Cargo/test worker; the limits and worker settings can be overridden.

## Out of scope

- Tab or terminal backgrounds, manual per-Space color selection, and changes to runtime protocol or session state.
