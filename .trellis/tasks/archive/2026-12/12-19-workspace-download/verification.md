# Verification

Linux amd64 on lab-aio (hack4fun), isolated workspace workspace-ui.5ryHdT.

- Linux cargo fmt --check and Clippy with warnings denied passed via ./hako just lint.
- The full hako test run passed 4,454 Rust tests with 18 skipped, plus maintenance, UI architecture, integration asset and documentation checks.
- After paste routing changes, 49 remote_workspace tests and three native_transfer tests passed. After the final checkbox glyph change, remote_workspace_download_marks_follow_tree_and_clear_on_root_change passed.
- The SSH server lab full probe verified upload review, drag and drop of multiple selections including a directory, background completion, file hashes and preservation of an empty directory. It also exercised a 611,631-byte PNG and rejection at 10 MiB plus one byte.
- Both preview installs used Herdr 0.9.5 protocol 22, SHA-256 f8a14bced3076e20e07b3f13afa9c6bdd04cc0ac9df2731884b886cd2879e8c0. Live handoff preserved both panes.
- Windows and macOS were outside this Linux build. Terminal font appearance and Kitty graphics support on the user desktop remain unverified.
