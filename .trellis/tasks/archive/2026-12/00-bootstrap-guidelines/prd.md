# Bootstrap Task: Fill Project Development Guidelines

**You (the AI) are running this task. The developer does not read this file.**

The developer just ran `trellis init` on this project for the first time.
`.trellis/` now exists with empty spec scaffolding, and this bootstrap task
exists under `.trellis/tasks/`. When they want to work on it, they should start
this task from a session that provides Trellis session identity.

**Your job**: help them populate `.trellis/spec/` with the team's real
coding conventions. Every future AI session — this project's
`trellis-implement` and `trellis-check` sub-agents — auto-loads spec files
listed in per-task jsonl manifests. Empty spec = sub-agents write generic
code. Real spec = sub-agents match the team's actual patterns.

Don't dump instructions. Open with a short greeting, figure out if the repo
has any existing convention docs (CLAUDE.md, .cursorrules, etc.), and drive
the rest conversationally.

---

## Status (update the checkboxes as you complete each item)

- [ ] Fill guidelines for ghostty-vt
- [ ] Add code examples

---

## Spec files to populate

### Package: ghostty-vt (`spec/ghostty-vt/`)

- Backend guidelines: `.trellis/spec/ghostty-vt/backend/`


### Thinking guides (already populated)

`.trellis/spec/guides/` contains general thinking guides pre-filled with
best practices. Customize only if something clearly doesn't fit this project.

---

## How to fill the spec

### Step 1: Import from existing convention files first (preferred)

Search the repo for existing convention docs. If any exist, read them and
extract the relevant rules into the matching `.trellis/spec/` files —
usually much faster than documenting from scratch.

| File / Directory | Tool |
|------|------|
| `CLAUDE.md` / `CLAUDE.local.md` | Claude Code |
| `AGENTS.md` | Codex / Claude Code / agent-compatible tools |
| `.cursorrules` | Cursor |
| `.cursor/rules/*.mdc` | Cursor (rules directory) |
| `.windsurfrules` | Windsurf |
| `.clinerules` | Cline |
| `.roomodes` | Roo Code |
| `.github/copilot-instructions.md` | GitHub Copilot |
| `.vscode/settings.json` → `github.copilot.chat.codeGeneration.instructions` | VS Code Copilot |
| `CONVENTIONS.md` / `.aider.conf.yml` | aider |
| `CONTRIBUTING.md` | General project conventions |
| `.editorconfig` | Editor formatting rules |

### Step 2: Analyze the codebase for anything not covered by existing docs

Scan real code to discover patterns. Before writing each spec file:
- Find 2-3 real examples of each pattern in the codebase.
- Reference real file paths (not hypothetical ones).
- Document anti-patterns the team clearly avoids.

### Step 3: Document reality, not ideals

**Critical**: write what the code *actually does*, not what it should do.
Sub-agents match the spec, so aspirational patterns that don't exist in the
codebase will cause sub-agents to write code that looks out of place.

If the team has known tech debt, document the current state — improvement
is a separate conversation, not a bootstrap concern.

---

## Quick explainer of the runtime (share when they ask "why do we need spec at all")

- Every AI coding task spawns two sub-agents: `trellis-implement` (writes
  code) and `trellis-check` (verifies quality).
- Each task has `implement.jsonl` / `check.jsonl` manifests listing which
  spec files to load.
- The platform hook auto-injects those spec files + the task's `prd.md`
  into every sub-agent prompt, so the sub-agent codes/reviews per team
  conventions without anyone pasting them manually.
- Source of truth: `.trellis/spec/`. That's why filling it well now pays
  off forever.

---

## Completion

When the developer confirms the checklist items above are done with real
examples (not placeholders), guide them to run:

```bash
python3 ./.trellis/scripts/task.py finish
python3 ./.trellis/scripts/task.py archive 00-bootstrap-guidelines
```

After archive, every new developer who joins this project will get a
`00-join-<slug>` onboarding task instead of this bootstrap task.

## Fork bootstrap acceptance

The user requested Trellis Plus initialization for this existing Herdr fork and a durable upstream synchronization policy. The original checklist above remains intact; use the following current-stage assessment rather than treating the generated package detection as the whole repository:

- **Ghostty-vt guidelines — project-owned replacement:** `.trellis/spec/trellis-plus/architecture.md` describes real wrapper, error, build and test examples; `AGENTS.md` remains the authoritative source of general Rust and compatibility rules. It also covers the root Herdr application that the generator did not identify as a package. Verify both implement and check contexts reference the shared policy and applicable details.
- **Code examples — project-owned replacement:** the architecture file points to existing `Terminal`, FFI conversion, Zig build and wrapper tests rather than inventing code or rewriting Trellis-generated scaffold files. The generated backend placeholders remain visibly unfilled.
- **TUI integration:** Ratatui establishes a terminal UI. The user explicitly declined project-local UI/UX Pro Max initialization; apply the normal project TUI checks. Browser preview and Playwright are not substitutes for the terminal UI.
- **Development setup:** `hako` runs the pinned Rust image as the invoking UID/GID and `scripts/hako-setup.sh` installs checksum-verified Zig, just, cargo-nextest, Bun and Node into the ignored `.devhome/` cache. A container init process reaps pane children and synthetic local account files let OpenSSH resolve the UID/GID. Herdr has no browser-preview service, so no `dev.sh` or published port is needed. A fresh isolated setup and repeat setup passed on Linux x86_64; aarch64 has not been executed.
- **Validation:** `./hako cargo build --locked`, a second build with an empty temporary target directory, formatting, Clippy, 4,149 Rust tests, 150 Python maintenance tests, the Bun integration/workflow tests, UI architecture checks and `./hako just docs-contract-test` passed. Earlier container-only failures were resolved by Docker `--init`, a UID mapping and a base image with a sufficiently recent Git. Full `./hako just check` remains incomplete because the Windows SDK is absent; no SDK license was accepted automatically. On 2026-12-07 the user explicitly accepted the Linux validation scope for this commit and archive; Windows cross-checking remains unverified. ShellCheck, `shfmt`, Bash syntax and a temporary argument/identity-conflict fixture also passed.
- **Provenance and candidate export:** the installed Trellis CLI and core are version 0.6.17; scripts, workflow, agents, `.trellis/.gitignore`, the generated guides/backend scaffolds and managed `AGENTS.md` block match the installed distribution. The config's extra package stanza is an initializer-generated substitution. A same-version isolated reinitialization reproduced every original metadata hash and added one for the later project-authored mainline. The license copy matches the installed CLI and core licenses. An isolated candidate-only export passed task-list, package-discovery and both context checks without local identity or platform directories; verify the final committed delivery snapshot independently.
- **Local platform recovery:** in an isolated copy with metadata but no local platform files, `trellis init --codex -y` incorrectly skipped Codex as already configured. The supported `--skip-existing` route generated local files and preserved the tested shared data but rewrote template-hash metadata, adding a hash for project-owned `.trellis/mainline.md`. `.trellis/spec/trellis-plus/initialization.md` records this limit; a fully verified, non-disruptive local setup route remains unresolved.
- **Existing layout discrepancy:** on 2026-12-07, Git and the mounted working tree still showed upstream-tracked files under the directories designated for removal, even though the user said they had removed them. The current task did not alter those paths. The Trellis-generated `.gitattributes` comment also references a nonexistent `spec/cli` path; its source template has the same text and was not customized.
- **Closure:** archive only after current-stage acceptance and the submit-ready gate are satisfied. Git commit requires the user's message alignment; the project's no-AI-co-author instruction overrides generic attribution guidance. Preserve unrelated dirty paths.

---

## Suggested opening line

"Welcome to Trellis! Your init just set me up to help you fill the project
spec — a one-time setup so every future AI session follows the team's
conventions instead of writing generic code. Before we start, do you have
any existing convention docs (CLAUDE.md, .cursorrules, CONTRIBUTING.md,
etc.) I can pull from, or should I scan the codebase from scratch?"
