# Sidebar and baseline evidence

- Read the complete root `AGENTS.md` before implementation or review; it exceeds the Trellis per-file injection limit and must be loaded directly.
- User instruction: limit compile resources after an unconstrained build made the host unresponsive. Run builds and tests with container limits of at most 2 CPUs and 4 GiB memory, Cargo build jobs set to 1, and test concurrency set to 1. At the time, `hako` had no resource-limit arguments, so earlier checks mirrored its container with explicit limits. Its defaults now enforce those limits directly; do not run unrestricted builds, benchmarks or checks.
- `ClientShellWorkspace.workspace_id` and `ClientShellAgent.workspace_id` already connect each Space and Agent. Local and aggregate endpoint rendering use `src/client/shell/sidebar.rs`, `agent_sidebar.rs`, `endpoint_sidebar.rs`, and `endpoint_agents.rs`.
- Generated workspace IDs are sequential public handles, and current session snapshots retain them. Endpoints are independent namespaces. An older restored snapshot without an ID gets a new one.
- The user selected sidebar backgrounds only and clarified that existing name text colors are illustrative, not a required source. All Agents in the same Space share one normal background; only the selected entry gets a stronger tint of that hue.
- The default theme and custom token rules control text and status foreground colors. Preserve those and the existing layout; arbitrary custom foreground and host backgrounds cannot be guaranteed to contrast with any fixed tint.

## Baseline, 2026-12-08

`./hako just bench-render-scale` executed the requested server/client pipeline profile but returned status 101 because the separately matched `native_file_render_scale_profile` requires working CoW retention and the container fell back to decoded graphics. The target profile itself passed. Median times at the benchmark's fixed geometry:

| Scenario | Panes/Spaces | Server pane surface | Client shell composition | Combined pipeline |
| --- | ---: | ---: | ---: | ---: |
| Background Spaces | 1 | 513 µs | 249 µs | 764 µs |
| Background Spaces | 15 | 525 µs | 264 µs | 794 µs |
| Active panes | 1 | 561 µs | 324 µs | 874 µs |
| Active panes | 15 | 602 µs | 302 µs | 914 µs |

Compare the same target profile after implementation and report the separate CoW test failure; do not claim the full benchmark recipe passed.

## Resource-limited baseline

After the user requested limits, the unchanged pre-implementation release test binary was rerun with 2 CPUs, 4 GiB and one test thread. It passed the targeted pipeline profile. Median server / client / combined times for background Spaces were 412 / 258 / 680 µs with 1 Space and 409 / 266 / 679 µs with 15. For active panes they were 465 / 315 / 774 µs with 1 pane and 511 / 290 / 804 µs with 15. Compare the updated profile under the same limits; benchmark results are noisy.

The first updated profile used the same limits and geometry. Its median server / client / combined times for background Spaces were 412 / 248 / 660 µs with 1 Space and 410 / 265 / 672 µs with 15. For active panes they were 419 / 274 / 692 µs with 1 and 510 / 282 / 787 µs with 15. The recipe again exited 101 because the unrelated native graphics profile could not use CoW retention; the target pipeline profile passed.

After the light-theme contrast adjustment, the exact pipeline profile passed again under the same limits. Median server / client / combined times for background Spaces were 437 / 259 / 704 µs with 1 Space and 438 / 267 / 721 µs with 15. For active panes they were 428 / 286 / 739 µs with 1 and 503 / 278 / 793 µs with 15. Compared with the resource-limited baseline, the client medians for 1 and 15 background Spaces changed from 258 / 266 to 259 / 267 µs, with the 15-to-1 ratio unchanged at approximately 1.03. No material client scaling regression is visible in this sample; measurements are noisy.

After the screenshot-driven color and terminal-appearance fixes, the same exact profile passed with the same limits. Median server / client / combined times for background Spaces were 464 / 242 / 709 µs with 1 Space and 486 / 262 / 749 µs with 15. For active panes they were 463 / 266 / 729 µs with 1 and 518 / 267 / 780 µs with 15. The background client medians changed from 259 / 267 µs in the previous sample to 242 / 262 µs, with the 15-to-1 ratio changing from 1.03 to 1.08; no material increase is visible in this noisy sample. The separately matched native graphics CoW limitation of the full recipe remains unchanged.

After the dark-tint, hover and marker revision, the exact profile passed twice under the same limits. The benchmark now supplies a fixed host background RGB (24, 24, 37) and asserts that the selection marker appears, so it actually exercises automatic coloring. In the second sample, median server / client / combined times for 1 and 15 background Spaces were 385 / 232 / 619 µs and 412 / 262 / 675 µs; for 1 and 15 active panes they were 406 / 265 / 669 µs and 480 / 263 / 742 µs. Previous client medians were 242 / 262 µs and 266 / 267 µs respectively; no material increase is visible, but the host event and new marker make the samples not strictly identical. The benchmark does not simulate pointer hover; hover behavior and repaint boundaries are covered by tests, not by this timing profile.
