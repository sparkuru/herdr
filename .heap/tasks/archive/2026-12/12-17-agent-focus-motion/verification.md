# Verification

Commit 99bfa572 fixes both client composition paths and retained patches. Independent review found no blockers. The regression checks the next visible wave across four ticks after focus loss. Interactive desktop focus switching was not manually observed.

On lab-aio, just check passed with 4369 tests passed and 18 skipped, including Windows lint and docs contracts. The 70-pane handoff test needed the release container limits after failing under default limits. Release docs passed using the required historical documentation objects. The render scale benchmark passed 7 of 8 profiles. The native image source profile needs CoW unavailable on this host. At 80x24 retained no-image rendering measured 10.264 to 67.765 microseconds for 1 to 15 panes. The 10-second visible CPU sample failed (+37.8%). Two 60-second samples passed against the original 0042 with hidden output +14.3% and visible output -7.4%.

Replaced the annotated 0042 tag and existing sparkuru/herdr release. Verified all 12 GitHub digests and notes. Linux and Windows built on lab-aio, macOS locally with a fresh Herdr build script. Verified native Linux x86_64, QEMU Linux ARM64, Wine Windows x86_64, static Mach-O and native mba ARM64 version. No native Windows or Intel Mac execution.

Backed up each binary beside its original as herdr.before-focus-0042.TIMESTAMP. Verified local, lab-aio and pve-iidaro Linux binaries against 55d5d8d13dbc7400fb26af1a7e6342a0795677e10cc9076cba8b966ed35fb384 and mba against 407f4bed304c8de68f7c2f729ca7538d4380b914aa4dca9d24ce72e1ccd7ede9. All default servers reported running and compatible. Existing processes left running.
