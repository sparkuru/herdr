# Checklist
Verify tag and archive digests, prepare release-specific Chinese notes with direct downloads and folded hashes. Compare each final manifest to its backup. After approval recheck remote state, update existing entries and verify URLs, assets, tags and latest.

## Review checkpoint
Backup and review root: dist/history-0010-0040/ (ignored). original/ contains release metadata, Latest, tag refs, annotated objects in tags.git and all 44 attachments. Verified original SHA-256 digests and 22 checksum pairs. All four commits form an ancestor chain. New tags absent locally and remotely at preparation. review/all.md includes full proposed bodies. review/manifest.json records exact names, hashes, source commits and IDs. All 22 archive hashes unchanged. Ten sidecars updated for renamed files.

## Completed
User approved the four bodies and authorized manifest d4ad4e449781505c473509ea8832e4613c507559f795f9e1f5b5449f3f9eb9eb. Pushed four annotated tags atomically and retained all original refs. Updated release IDs 474644287, 476321189, 481320682 and 482826315 in place. Renamed ten archives and verified ten replacement checksums before removing superseded sidecars. All 22 archive IDs and SHA-256 digests unchanged. Verified original publication times, stable visibility, titles, bodies, all 44 uploaded digests, HTTP 200 on all 44 new attachment URLs, 0040 Latest and all eight tag targets. Evidence in dist/history-0010-0040/verified.json and links.json. No branches pushed. Old download URLs may no longer resolve.
