# 2026-12-17 Linux x86_64

- Built on lab-aio (hack4fun) in /home/lsf/herdr-polish.dK9iO6 from f737f122 with current TUI changes. Local preview on apne3-ops-bastion-04 matches SHA256 33c194231880727cdc974fd2018fb6550999b29b85f55b4730097e4586ebabdc. Backup .local/preview/herdr.prev-02084dad. No server restart.
- Hako just lint passed. Raised HAKO_PIDS_LIMIT to 4096 for live handoff. Fixed the search clear test to account for capability discovery. Final cargo nextest run --locked --no-fail-fast passed 4365, including one leaky, 18 skipped. Maintenance, UI hot path, integration assets and docs contracts passed after adding the configuration reference.
- just bench-render-scale at 120×40, client composition median in microseconds for 1/15. Background workspaces 425/457 before and 390/418 after. Active panes 539/776 before and 456/457 after. Shared host, indicative only. Both runs passed 7 profiles and failed native_file_render_scale_profile because the filesystem lacks CoW retention.
- Native status local and remote, protocol 22 generation 1, both compatible and running v0.9.5-sparkuru-patch-v0.4.1-0041. Local stale binary flag, no restart requested. Files, text, Git and search available. Checked Git states, RemoteDemo matches and non-repository plain folders on both hosts. No interactive desktop or Windows run.

## Done iteration

Linux x86_64 lab-aio build 4b4bac1aa635a3271df3aa2c71116851382ebba0f898e4f3b4710f026e7d4f70 verified locally. Backup herdr.prev-4035ae12. Remote status compatible, running. 452 client tests passed including per-tick patch comparison and acknowledgement. Formatting, Clippy, UI architecture, docs and translation checks passed. No live interactive acceptance. At 120×40, client composition medians for 1/15 background workspaces went from 373/407 to 380/405 µs and active panes from 453/454 to 444/439 µs. No separate Done timing. 7 scale profiles passed, native file profile still lacks CoW retention.

## Final review

User accepted the local preview. Native Workspace shares the sidebar surface and hides Git outside work trees. Verified the repository probe on a clean root, subdirectory, linked worktree and ordinary directory. Linux x86_64 preview SHA-256 c83f482a55fb77fc06781cf2caa0c7c128e0c785b90cc37e0e3bf5611f3da84e. Backup herdr.prev-4f25a3cb. On lab-aio, 853 focused tests passed. After provisioning the existing SDK, ./hako just check passed with 4369 Rust tests and 18 skipped, maintenance checks, Windows lint and documentation tests. No manual cross-platform visual matrix. The prior filesystem CoW benchmark limitation remains.
