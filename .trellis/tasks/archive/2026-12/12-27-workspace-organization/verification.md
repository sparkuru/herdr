# Workspace organization acceptance

## Environment

The controller on apne3-ops-bastion-04 supplied the working tree based on b9a44043. Linux x86_64 builds and behavioral tests ran on lab-aio (hack4fun), in the private Hako workspace under /opt. The final source comparison used SHA-256 for the Rust source, tests and generated schema. The terminal probes used separate private directories, their own sockets and test processes. No existing server was stopped or moved.

## Final gate

Implementation dcd686ae. Hako snapshot Bu7tUZFZ produced Linux x86_64 Herdr 0.9.5 with SHA-256 `893047760f5f64516867b0e3a5783359e9c8d113e026e8d46e15a4599c390e2d`. The final CLI and UI runs used that binary. The repository preview matches it. A backup of the previous preview is under .local/preview/organization-FJaeL8xs/.

The first full run stopped during the 70-pane file descriptor handoff. After increasing the isolated process limit, that test passed alone and in the full suite. Final just check passed with 5 CPUs, 9 GiB, HAKO_PIDS_LIMIT=1536 and HAKO_TEST_THREADS=3. Nextest ran 4727 tests successfully with 21 skipped. Formatting, Clippy, maintenance, UI architecture, integration assets, Windows cross lint and docs checks passed. The Windows application was not run. Generated the API schema on the remote host and verified the frozen endpoint contracts unchanged.

## Native interaction

- All 13 organization.py cases passed with successful cleanup. They cover baseline, folding, divider resize and reset, hiding and restoring both kinds of entry by menu and drag, menus, moving a Tab, an Agent or an ordinary Pane, and returning from Background via a menu or drag. The pane case sends Alt + left drag as terminal mouse input and checks that the original Agent stays behind.
- organization_cli.py verified six terminals and 30 input deliveries. It checked process start identity, PID, TTY, cwd, environment marker, terminal identity, focus, tab labels, ordering, 0.375 split ratio and single ownership. It exercised a unique eight-digit prefix, interactive selection, invalid targets, same-session moves, new and existing sessions, and whole Space transfer with an independent Background member. The hidden split followed its terminal on the same-session round trip.
- Fault tests covered a replacement server with reused IDs, a remounted pool member, failure during standby, directory sync errors after publication, interrupted rollback, an exited promoted member, crash recovery, simulated reboot and callback routing. No physical reboot was performed.
- The native Files and Git provider follows the client's focused terminal unless pinned. Separate tests exercise split selection, stale responses and pinned roots. Installed plugins keep their existing context contract. Host mouse bindings can intercept Alt before Herdr receives it.

## Fixed geometry

Median client composition time at 120 × 40 in microseconds, from just bench-render-scale. Measurements are observations on a shared host.

| Layout | Baseline 1 | Baseline 15 | Candidate 1 | Candidate 15 |
| --- | ---: | ---: | ---: | ---: |
| Background workspaces | 382 | 417 | 406 | 423 |
| Active panes | 456 | 448 | 447 | 449 |

The 1 to 15 increase was 17 µs for background workspaces and 2 µs for active panes. Seven profiles passed on the default filesystem. The native file profile requires copy-on-write retention. The same optimized binary passed that profile separately on private Btrfs with 905 and 1009 µs medians at 1 and 15 populated panes (baseline 912 and 1012).

## Operational boundaries

Group moves need compatible supervised local sessions under one user and Herdr home. They do not move files between hosts. A group may need server restart to reconcile an interrupted move. Check both sessions before retrying. Client presentation and ownership have separate persistence. A preferences failure does not retry an already committed transfer. Explicit pin and worktree group metadata do not travel to a new Space. Background entries without a verifiable old Pane binding do not inherit an inferred hidden state.

Local default and review were running at inspection. Remote default reported v0.9.5-sparkuru-patch-v0.6.0-0060, endpoint generation 1, protocol 22, Files, plain text, highlighting, Git, search and color thumbnails. Kitty graphics was unconfirmed. Checked existing repo and plain samples on both hosts, including staged, unstaged and untracked entries. The status query did not exercise new moves against the installed service. No installed executable was replaced.
