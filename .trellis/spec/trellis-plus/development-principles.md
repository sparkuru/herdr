# Development Principles

Herdr is a released terminal application, not a disposable greenfield prototype. Preserve published APIs and endpoint compatibility, user data, release contracts and established fork behavior where they apply; `AGENTS.md` defines the specific contracts. For an unreleased internal surface with no such obligation, change the implementation and its callers together instead of creating speculative compatibility layers.

Prefer the existing execution path, models, error handling and tests. Keep changes limited to the requested behavior; do not add a dependency, abstraction, refactor or fallback without a concrete need. Preserve data unless its disposability and replacement are established. Protect existing uncommitted work and clean up only artifacts created by the current task.

Reproduce defects and trace their actual path before choosing a fix. Validate the user-visible behavior and relevant failure cases with the smallest useful existing checks. Do not weaken assertions, hide errors or treat a mocked path as proof of a live integration. Report hypotheses, unavailable checks and unverified behavior separately from observed results.

Keep `readme.md` and `herdr-README.md` human-owned: read them as context, and change them only when the user requests the change or an authorized upstream synchronization needs it. Unreleased user-facing documentation follows the project rules in `AGENTS.md`. Record task evidence in the normal Trellis task; avoid redundant planning and documentation files.

For development access, use existing configuration and avoid unnecessary authentication friction only in an explicitly local development environment. Do not expose services to untrusted networks, disable production safeguards, commit secrets or treat a development label as authorization to delete data. Herdr's TUI has no browser preview service requirement.
