# Native UI/UX verification

Linux x86_64. Source baseline 3ec1b907 plus uncommitted client and docs changes. Native client code only. The existing service, application protocol and plugin permissions are unchanged.

| Surface | Delivered and checked | Desktop follow-up |
| --- | --- | --- |
| Activity and toolbar | Activity selection uses the native tab palette. Files and Git use padded hit areas without brackets. Checked compact and full toolbar geometry. | Compare simultaneous open sidebars, hover exit and light/dark terminal backgrounds against reference.png. |
| Files and paths | Right-click file or folder. Root menu via … or right-click. Checked stale rows, no left activation and outside press/release routing including a batched press. | Check the four path actions and destination prompts on a compatible SSH server. |
| Transfers | Transfers opens from the footer or root menu. Scroll or select rows, use the history context menu and clear finished records with Clear. Stage drop arms temporary delivery. | Check live upload/download progress, cancellation scope and batch review. |
| Actions | Root menu opens local favorites for a matching SSH target. Insert and Run... have separate flows. Execute requires a fresh confirmation frame. | Inspect a configured favorite in a real shell. |
| Image receipts | Original focused pane menu exposes copy and reinsert. Replacement receipt, expiry and application passthrough remain guarded. | Check a live clipboard with a receipt-capable endpoint. |
| Search and preview | Search toggles share theme selection and hover. Preview describes click-to-close and preserves its keyboard input. | Open README.md and search RemoteDemo in both sample sets. |
| Plugin consent and fallback | Sensitive activation lives in src/cli/plugin/permissions.rs. Retain explicit CLI consent. The native browser and third-party plugin PTY have distinct mouse paths. | Local registered panels may take precedence. Direct SSH depends on server capabilities. |

## Host evidence

- Local apne3-ops-bastion-04. Existing preview and installed SSH binary both report 0.9.5 with SHA-256 e3f5384559c6bdac48ea9c54b985693098ece35be6ee65f167e0af5cd9b7cd0f. Local default server v0.9.5-sparkuru-patch-v0.4.0(0040) reports a stale binary but a compatible endpoint. Graphics disabled by local configuration.
- lab-aio resolves to hack4fun. Default server running 0.9.5, protocol 22, generation 1. Both report files, Git, plain text and search. No syntax highlighting. SSH image preview unavailable. These status fields cannot certify live transfers.
- Both sample repos contain staged README.md, modified src/main.rs and untracked notes.txt. Both plain directories are outside Git. The local plain path links to /home/wkyuu/herdr-preview-files/plain, with the old nested directory retained at .local/preview/files/plain.before-native-uiux.
- No per-pane or per-client fanout loop widened. Activity painting remains a single pass over four controls per desktop composition. Hover uses client mouse events. No Windows or release publication work.

## Build and checks

User approved backup and replacement of the local preview only. Built with `./hako cargo build --release --locked --bin herdr` in /home/lsf/herdr-uiux.lCh1FT on hack4fun. Verified identical SHA-256 2c5a723137a53658c3aae029d9cd528ec05f52d26904e105be97e7e333a186ad on the local preview. Backup .local/preview/herdr.prev-lCh1FT retains the prior hash. Both native status commands executed from the updated preview. Neither daily server was restarted.

Passed focused context_menu checks, the additional native_context_menu outside-click regression, just lint and just docs-contract-test (7 tests). The first just ci run exhausted the hako container PID limit in live_handoff. Retried its ci-tests stage with HAKO_TEST_THREADS=2 and HAKO_PIDS_LIMIT=2048, without changing tests or application behavior.

The ci-tests retry passed (4,342 Rust tests, 18 skipped), including maintenance, UI hot-path architecture and integration checks. Manual desktop comparison and live transfer actions remain unverified.

## Desktop feedback revision

Inactive shell tabs and both add buttons use the Files/Git hover colors. The Spaces action now reserves one row. The launcher uses horizontal ASCII dots. Initial short-layout tests caught overlapping labels when the dots were counted vertically. Corrected the geometry and passed Linux just ci on hack4fun (4,343 Rust tests, 18 skipped), including hover, leave, selected tab preservation and short layouts. No new work in pane-scaled loops. Cross-terminal visual review of the revised build remains pending.

Built in /opt/herdr-workspace/builds/herdr-uiux.lCh1FT. Verified local preview b738f2c35ea1a7e53080dcba70f0deff4879ecad71e88177fea15069f3042e9a, with previous build at .local/preview/herdr.prev-2c5a7231. Remote default server stopped during the separate workspace migration. Its live capabilities are unknown.

## Files and Transfers revision

On hack4fun, Linux x86_64, the focused remote_workspace run passed 21 tests. Final just ci passed 4,346 Rust tests with 18 skipped, plus maintenance, architecture and integration checks. All seven docs contract tests passed. Verified the release build from /opt/herdr-workspace/builds/herdr-uiux.lCh1FT against the local SHA-256 5cb18f35a9111026ffe686f8c34dd1118da851594c1c0e69e16fc1bd4b318f9b. Backed up the previous preview to .local/preview/herdr.prev-b738f2c3 before replacement. Both default servers were running and compatible. No service changes. Added empty/ in both sample repositories. Native status checked, interactive cross-terminal and real transfer checks pending.

## Native Search header

On hack4fun, just test-one search passed all 36 selected tests. Coverage includes 32 synthetic geometries, mouse hit testing, underline extent, idle placeholders and Unicode editing. Below the supported 12-column minimum, six or nine columns in compact mode can leave no room for status text. Verified Linux x86_64 release SHA-256 605f589c4934e55044f43e6b4f3fe5287eeab7b23c1d604dd5a1b11ab6e67c06 before swapping the local preview. Backup .local/preview/herdr.prev-416f1efd. Both native status checks report Search available. No server changes or live terminal visual acceptance.

## Upload paste and panel routing

Verified the local 484-byte source exists, the same path with trailing whitespace fails, and the remote target supports anonymous temporary files. The actual original paste bytes were unavailable. No user file was uploaded. On hack4fun all 16 transfer tests and 7 docs contract tests passed. Verified release SHA-256 162c8ad263752ac5672e84f587525171bd6e002f968dc2cfdec96a336543b6c1 and backed up the preview to .local/preview/herdr.prev-605f589c. Both services remain running. Live Dolphin to Konsole drag and drop pending.

## Scrollable transfers and successful upload refresh

Linux x86_64 on hack4fun passed filtered just ci (38 transfer, remote workspace and search tests, formatting, Clippy, maintenance, architecture and integrations) and seven docs tests. Covered 18/24/30/44/62 columns, Unicode, sampled progress, saved download names, scroll and stale footer clicks, batch refresh and selection. The release SHA-256 matched 4d1ffa71e1c7208ca8607146e3a4e1b245ac7842e02d8d46b4b5dec08b252469 on both hosts. Previous preview at .local/preview/herdr.prev-162c8ad2. Native status checked. Live drag-and-drop and progress under real SSH traffic still require visual acceptance.

## Inline upload and mouse-first refresh

lab-aio Linux x86_64, just ci passed (4360 passed, 18 skipped), docs-contract-test 7 passed. Input, focus restoration, refresh during upload and footer hit testing at 12–65 columns covered by automated tests. Preview SHA256 2b38a60d409a14138a4364ad5e282a31c4a2abbc0b74de1dd1fd23d9eea4b819. Backup herdr.prev-4d1ffa71. Native remote status confirmed compatible 0.9.5. Live interactive SSH transfer remains unverified.

## Review batch append

lab-aio Linux x86_64 just test-one transfer passed 27 cases, docs-contract-test passed 7. Automated coverage includes append, overflow, directory retention, scrolling, mouse selection and confirmation. Native remote status running and compatible. Desktop drag gestures not manually tested. Local preview 5769ff140c92cc4dec00056899261e8ab01a567202ac856ddb143d9b568559b0, backup herdr.prev-2b38a60d.

## Upload multi-drop and Clear

Recording 10.14.48 showed multi-selection rejected and consecutive paths concatenated. Automated transfer tests passed 28 cases including transfer_prompt_repeated_drops_review_the_original_destination and Clear during active/queued work. Docs contract passed 7. Desktop drag not repeated manually. lab-aio Linux x86_64 build 02084dada4cb7437a1df12fa86d2b732bf86d690ef5734b5daaefbe04d137251 installed locally after backup herdr.prev-5769ff14. SSH status compatible and running.

## Archive review

User screenshots and the desktop recording informed the hover, Search, Transfers and Upload revisions. The final multi-file fix was exercised with simulated terminal paste and pointer events. No live desktop drag replay was performed after that fix. The desktop follow-ups in the table are optional checks, including real clipboard receipts, configured favorites, live cancellation and comparisons across terminal fonts. The user approved archiving with those limits. The latest preview evidence above supersedes intermediate service and binary observations.

Final Linux x86_64 checks on lab-aio for d81f48dbc2bae2d9ce5b412f20216432d51fae08 passed formatting, Clippy, 4362 Rust tests (18 skipped), maintenance, architecture and integration checks. The separate docs contract passed 7 tests. The full just check command stopped at windows-lint because the Windows SDK configuration was absent. Windows is outside the default Linux scope.
