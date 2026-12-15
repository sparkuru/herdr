# Implementation
Inventory plugin references and native tests. Remove obsolete files, update provider selection, current docs and specs. Validate native and third-party selection, release metadata and applicable Linux checks on isolated lab-aio. Review staged paths before commit.

## Verification
- lab-aio Linux x86_64, isolated hako, just ci passed (4337 Rust tests passed, 18 skipped), cargo fmt --check and just release-docs-check passed. Windows lint outside Linux scope.
- Isolated tmux with sh and git only on PATH: verified native Files with no installed plugins, AM and untracked Unicode filenames, README preview, pin/unpin, literal search result on line 2 and following a non-repository folder.
- Verified HERDR_FORK_VERSION=0.4.1 with --version and status --json, decimal boundaries and rejection of malformed inputs. No release or installation change.
- Independent review and diff comparison completed. Source commits 6f045e80 and 986e1f66.
