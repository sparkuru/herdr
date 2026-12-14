# Files and Git

From the checkout, run `herdr plugin link ./examples/plugins/files` with a
build of this fork. The plugin uses Python 3.10+ on Linux or macOS. Git is
optional. The local panel opens the first enabled surface in plugin ID order.
If another surface opens, disable it first.

On a local desktop with mouse capture, drag the activity bar's right edge to
resize it from 4 to 7 columns. Click **HERDR** to show Spaces and Agents.
Click it again to hide them and return keyboard focus to the terminal.
**WORKSPACE** toggles the docked plugin independently.
Short windows use icons (`▦`, `▤`) as needed,
keeping **HERDR** in full whenever possible. The bottom `☰` opens the global
menu. Click the `+` below Spaces to create a workspace.

Open **Show plugin panel** from the global menu or press the default prefix
**Ctrl+B**, then **u**. Use the prefix followed by **Tab** to transfer focus.

| Action | Mouse | Keyboard |
| --- | --- | --- |
| Move selection | Wheel | ↑ / ↓ or k / j |
| Toggle folder or preview file | Click row | Enter or Space |
| Expand or collapse folder | | → / ← |
| Switch Files and Git | Click title | g |
| Collapse all folders | Click ⊟ | c |
| Refresh both views | Click ↻ | r |
| Pin the displayed root regardless of the highlighted row | Click Pin | p |
| Enter a directory relative to the root or an absolute path | Click the unpinned folder name | P, then Enter or Esc |
| Resume following the first Pane | Click Unpin or the pinned folder name | u |
| Exit the plugin | | q |

Files follows the first Pane in the current Tab's unzoomed layout. A pin
overrides this for the Space across Tabs and clients. The plugin stores
only pins in its state directory. A restored Space reuses its pin when its
session and saved identity match. Without a workspace key, browsing still
works and pinning is unavailable.

Dotfiles and ignored folders remain visible. Symlinks carry an @ and are
never recursively expanded. Scans are limited to 4,096 entries, 128 directories
and 64 levels. Pin a subdirectory to narrow the listing. The visible panel
checks for changes every 1.5 seconds and coalesces refresh requests.

Tree marks use Git porcelain XY (index, working tree). The Git view lists
changes throughout the selected directory's worktree. A file can appear in
both groups. Untracked files appear under Changes. Git output is capped at
2 MiB and 10,000 changes, with a three-second timeout per command. The panel
does not edit files or stage changes.

Click a file or press Enter or Space to preview UTF-8 text, PNG or JPEG
in the terminal area. Choose another file to replace it. Returning focus to the
terminal closes the preview. An older host still shows the selected path.

The footer always shows pin, unpin and refresh. Unpin is disabled until a
folder is pinned.

## Search

Install ripgrep (`rg`) on the machine running the plugin. Click **SEARCH** on
the left to search the pinned folder or the first Pane's directory. Type to
search. Click **Aa** for case sensitivity, **ab** for whole words or `.*`
for regular expressions. The keyboard equivalents are Ctrl+T, Ctrl+W and
Ctrl+R. Press Ctrl+A to select the query, Ctrl+C or Esc to clear it, or Enter to refresh. Click a file heading to fold
its matching lines. Click a result to see its path and line number.
Use **WORKSPACE** to return to the file tree. Switching panels resets
the query and expanded folders. Closing and reopening the same panel keeps
its state.

Search is read-only. It includes hidden files, skips .git, follows ripgrep's
ignore rules and skips files larger than 8 MiB. A query is limited to 256
characters. Results stop at 500 matching lines, 2 MiB of output or five
seconds. The first match on each line is highlighted.

Run the plugin tests from the repository root with
`python3 -B -m unittest discover -s tests/file_plugin`.
