# Editor Pane verification

Linux x86_64, f9d79eaa plus working changes, hako remote lab-aio (hack4fun). No release, service restart or installed binary replacement.

- Isolated debug PTY with real mouse events, intermediate builds. Opening aaa.txt beside a shell and changing it on disk replaced EDITORONE with AFTERCHANGE. Checking bbb.txt and aaa.txt in reverse order and dropping together showed Open beside · 2 files and two tabs in tree order. Git > aaa.txt > Split updated +CHANGEDONE to +CHANGEDTWO with CLI visible after focus returned to the shell.
- Release render scale, prior to narrow warning fix. Median microseconds for 1 → 15 active panes, server 635 → 734 (+16%), shell 458 → 458. For 1 → 15 background workspaces, server 650 → 609, shell 425 → 445. These compare pane counts on the candidate, not revisions. 7/8 profiles passed. native_file_render_scale_profile requires CoW source retention at native_graphics.rs:1061. Host has tmpfs and ext4, decoded fallback failed the source-only precondition. No relaxation of the assertion.
- Earlier failures recorded in testing.json. Initial nested PTY probe failed to produce the shell size file. A CLI prompt alone does not verify command execution.
- Drafts remain per view. Saved versions protect against conflicting writes. No manual dual-host user-session, image protocol or concurrent-client acceptance claimed.
- Final Linux lint passed. CARGO_PROFILE_TEST_DEBUG=0 cargo nextest run --locked --no-fail-fast ran 5274, passed 5273, skipped 23. Only generated_protocol_schema_artifact_is_current failed. Regenerated docs/next/api/herdr-api.schema.json on lab-aio and ran the test again without the update switch, 1 passed. Maintenance, UI hot path, integration assets, docs contract and git diff --check passed.
- Final isolated PTY with two stacked terminals and a complete initial prompt passed. Actual stty size changed from 18x110 and 17x110 to 18x53 and 17x110 after dropping aaa.txt in the upper terminal. External file change showed AFTERCHANGE.
- Verified preview SHA-256 d747697649375a9eed7c8926c95d9b13f158c17f882ad830b22c647fdb9661b3 from test build, version 0.9.5 protocol 22 generation 1. Local apne3-ops-bastion-04 and remote hack4fun have 0081 installed, default services running 0080, so targeted nested splits require a newer service. Sample repo and plain directories retained.

## 2026-12-31 Notes and Editor interaction follow-up

- Linux x86_64 on hack4fun via hako remote. The 4 GiB test build received SIGKILL. The documented 9 GiB build completed. Intermediate full nextest ran 5274 tests, 5255 passed, 19 client failures and 23 skipped. After corrections the client filter passed 1317/1317. Later focused runs passed 137/137 for Notes, selection and drag, then 131/131 for the final Notes fixes including stale clipboard handling. No second full suite claimed.
- Formatting, Clippy with warnings denied, UI hot path, docs contract, maintenance and integration asset checks passed. Preview test profile SHA-256 e4c1d1f8496d3cd612b6c9330ae16b14c76c426b77203b5b8c72a48dd5f23289 verified after transfer. Native status on apne3-ops-bastion-04 and lab-aio (hack4fun) reports default servers 0081 and 0080 respectively, both installations 0081. Both advertise compatible protocol 22, Files, highlight, Git, search and color thumbnails. No install or server changes.
- Existing test sample repositories and non-Git directories checked. External macOS shortcut interception, actual IME candidate location and Kitty graphics not verified. An inactive connection may delay pending Notes writes or miss a receipt until reactivation. This pre-existing endpoint scheduling limitation is distinct from switching G/W/T or splits in one connection.
- just bench-render-scale 7/8. Fixed geometry 1 → 15 active panes median server 608 → 713 µs, client 476 → 477 µs. Background workspaces server 586 → 590 µs, client 426 → 470 µs. Same CoW source-retention precondition failed at native_graphics.rs:1061, with decoded fallback. No assertion changed.

### 2026-12-31 Editor interaction pass (pending integrated validation)

Reviewed held-pointer footage, including target transitions around 10.5–12.5s. The capture has no raw mouse events. Intermediate remote snapshot passed 50/51 focused tests with a header palette mismatch. Subsequent header, menu guard and held-drag test edits await validation. Automatic review denied the integrated client test source sync to lab-aio. No local build fallback or preview replacement. Heap task validation and git diff --check passed.

User authorized lab-aio. 1324/1325 client tests passed, then 1/1 after correcting the draft assertion for file_append's newline. Rustfmt, UI architecture, docs, Clippy (-D warnings) and Linux x86_64 test-profile build passed. Logs /tmp/herdr-1231-polclient and /tmp/herdr-1231-polend. SHA256 db614e602534a6f199ec25deefc9f7c1caf3a87fc965f6cee987cb62a7a609ff verified before switching preview. Native status on apne3-ops-bastion-04 (0081) and hack4fun (0080) compatible. Physical drag, native organization probe and prior CoW benchmark remain unverified.

### 2026-12-31 Third interaction pass
Intermediate stale chrome background assertions (1323/1325), then Find fill (1328/1329), corrected for button surfaces. Final lab-aio /tmp/herdr-1231-r3end 1329/1329 client, fmt, UI hot path architecture, docs 7/7, Clippy all targets and Linux test-profile build passed. Preview SHA256 cd659b9d4bf959f5b92793546decd0a731c6f2f38aaa1ebddef21a01a9b303ec verified. Local 0081 and remote 0080 services compatible. Physical Konsole hover, drag and font rendering not tested.

### Source path drops
hack4fun Linux x86_64 /tmp/herdr-1231-pathall 1336/1336 client tests, fmt, architecture, docs, Clippy and test-profile build passed. Last test-only Notes scope/readonly additions verified by /tmp/herdr-1231-pathnote fmt + 3/3. SHA256 ed0113c44ffebb0c0d698acdf63b304f18f42d3cd881897e4062b32cd209f912 verified before local preview switch. Local 0081 and remote 0080 status compatible. No physical mouse acceptance. Transformed Markdown preview lines reject ambiguous drops.

### Unified native context menus
Source review and git diff --check completed. Remote fmt preflight stopped before sync (/tmp/herdr-1231-menufmt). SSH alias lab-aio returned lab-aio instead of the configured hack4fun. Pending host confirmation, formatting, compilation, client tests, UI checks and interactive validation. The ed0113c44ffe preview predates the menu work.

User confirmed builder rename to lab-aio. /tmp/herdr-1231-menuall 1344/1345 passed, old path click coordinate landed on new separator. Updated coordinate and narrowed two internal field visibilities. /tmp/herdr-1231-menufinal targeted rerun passed, fmt, UI architecture, docs 7/7, Clippy all targets and Linux test-profile build passed. Verified preview SHA256 e76636d309987b1e4d00b633c10a1f0399d5cd37b7b9694fe8b34a4a79b24065. Native default status compatible locally 0081 and remotely 0080. Mouse interaction not manually tested.

### Final pre-commit checks
Work commit 7f2f7d21. Linux x86_64 lab-aio just ci-tests passed, 5310 passed and 23 skipped, plus maintenance, UI architecture and integration assets. Windows cross lint excluded by fork policy. Earlier CoW benchmark limitation remains.
