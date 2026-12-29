# Version inventory

Source inspection against this checkout on 2026-12-11. Examples use current source constants, not a claim that a fork release was built or published. `target/release/herdr` is a pre-existing executable, whose source revision was not established.

## Identity and construction

- `Cargo.toml:3` and the `herdr` entry in `Cargo.lock` currently contain upstream base `0.9.5`.
- `src/build_info.rs:3` uses that base. `version()` returns the base for `stable`, `<base>-<channel>` for a non-stable channel without a build ID, or `<base>-<channel>.<build_id>` when the ID is provided. `HERDR_BUILD_CHANNEL` and `HERDR_BUILD_ID` are compile-time values, defaulting to stable / empty. `build.rs:5` tracks changes to `HERDR_BUILD_COMMIT`, but `src/build_info.rs` does not read or display that variable.
- A plain build therefore reports `0.9.5`; it does not prove fork provenance. At initial inspection, the existing user-edited fork policy described `v<upstream-version>-sparkuru-patch-v<fork-version>` without a numeric suffix. The user's subsequent decision supersedes that convention with `v<upstream-version>-sparkuru-patch-v<fork-version>(<four-digit-version>)`; see `.trellis/spec/trellis-plus/fork-release.md` for the updated desired contract. It has not been implemented in the current build metadata code.
- The pre-existing `target/release/herdr --version` printed `herdr 0.9.5`; `status client --json` reported version `0.9.5`, channel `stable`, protocol `22`, and endpoint generation `1`. This only observes that executable, not the installed system binary or a fresh build of the current tree. The JSON `channel` comes from legacy configuration, not the compile-time channel or an active updater (`src/cli/status.rs:284`; fork-release policy).

## Human-readable Herdr application version

| Surface | Current behavior and condition | Evidence |
| --- | --- | --- |
| `herdr --version` / `-V` | `herdr <build version>`, no leading `v`. | `src/main.rs:711` |
| `herdr status`, `herdr status client`, `herdr status server` | Client and server each have `version: <value>`; server only appears while running and may be `unknown`. Local client and connected server may differ. | `src/cli/status.rs:82`, `src/cli/status.rs:125`, `src/cli/status.rs:141` |
| Local server compatibility error | When an existing server cannot satisfy endpoint requirements, reports `server: v...` and `client: v...` plus endpoint generations; unavailable version can become `vunknown`. | `src/server/autodetect.rs:159` |
| Remote install / handoff messages | Depending on remote server state, reports running server with `v` and the local/prepared binary without `v`; some messages ask for a stop. Missing remote version can become `vunknown`. | `src/remote/attach.rs:2280`, `src/remote/attach.rs:2557` |
| Local handoff error | On expected-version mismatch reports expected and actual versions with `v`. | `src/server/handoff.rs:258` |
| Plugin minimum requirement failure | Says `plugin requires Herdr <required> or newer; current Herdr is <current>`. `current` deliberately comes from the base version, not necessarily the full fork build identity, because this is a compatibility comparison. | `src/app/api/plugins/manifest.rs:227`, `src/update.rs:87` |

The inspected TUI rendering code contains release-notes and product-announcement headings with `v<version>` (`src/client/shell/overlays.rs:342`, `src/client/shell/overlays.rs:470`), but this fork disables self-update, skips those startup values, and strips them from endpoint snapshots (`src/update.rs:2186`, `src/app/mod.rs:482`, `src/client/shell/state.rs:8`). They are retained code rather than normal active fork UI surfaces. A source search did not identify a persistent Herdr application version in the normal TUI; the interface was not live-tested for this inventory.

## Machine-readable and build/distribution surfaces

- `herdr status [client|server] --json` serializes client/server `version`; the full status may also compute `server_binary_stale` by comparing that string with the client build version (`src/cli/status.rs:234`, `src/cli/status.rs:375`). Do not assume a presentation-only change is behavior-free.
- The server `ping` JSON response and `herdr api snapshot` / `session.snapshot` include the server's version (`src/api/server.rs:560`, `src/app/api/session.rs:65`, `src/cli/api.rs:56`). Stable endpoint welcome includes `server_version`, and the client logs it on handshake (`src/protocol/endpoint.rs:176`, `src/client/handshake.rs:280`). Published endpoint/API compatibility applies.
- Every new pane receives `TERM_PROGRAM_VERSION=<build version>` (`src/pane.rs:105`).
- Server handoff checks expected application-version equality (`src/server/handoff.rs:258`); remote bootstrapping uses the build version in lookup and Windows custom-package identity (`src/remote/attach.rs:1939`, `src/remote/attach.rs:2187`). Preserve the no-upstream-download fork contract.
- Fork tag guidance is in `.trellis/spec/trellis-plus/fork-release.md:17` and build instructions in `docs/fork-release.md:23`. Existing `distribution/latest.json` and `distribution/preview.json` are upstream release metadata, not evidence of an active fork updater or a fork release. Other tools, dependencies, published documentation, and historical tags carry their own version references.

## Other version domains

- Private wire protocol and endpoint protocol generation appear in `herdr status`, JSON, API and errors. `src/protocol/wire.rs:1759` even calls the integer a client/server `version`; it is a protocol version, not the Herdr package version.
- Agent-detection manifest versions appear in `herdr server agent-manifests` / `update-agent-manifests` and `herdr agent explain` (and JSON), including active and cached remote versions (`src/cli/server.rs:166`, `src/cli/agent.rs:138`).
- Integration asset migration versions appear in `herdr integration status`, e.g. `current (v5)` or `outdated (v4 < v5)` (`src/cli/integration.rs:67`). The integration settings/API report the state, not these numeric versions (`src/api/schema/integrations.rs:12`).
- Plugin versions appear in install/update preview and `herdr plugin list --json` / API; the plain plugin list does not print the plugin version (`src/cli/plugin.rs:79`, `src/cli/plugin.rs:883`, `src/cli/plugin.rs:955`, `src/api/schema/plugins.rs:48`). Plugin minimum Herdr version is a different field.
- Third-party agent minimum versions can appear in integration installation warnings/errors; currently the Kimi integration checks its CLI version (`src/integration/version.rs:10`, `src/integration/version.rs:46`).
- API schema, persisted data, build tools and dependencies also have version numbers. These are not Herdr application versions and may have independent compatibility rules.

## Scope and risk to resolve

After this inventory, the user specified the desired Herdr version, tag, status, and release-archive format and selected the `1.2.1` numeric encoding in `prd.md` and `.trellis/spec/trellis-plus/fork-release.md`. Implementation and machine-readable compatibility changes remain deferred. Preserve existing pre-task edits in the fork policy.

## Numbering research and decision

- [SemVer 2.0.0](https://semver.org/spec/v2.0.0.html) defines `major.minor.patch` and optional pre-release and build metadata, not a universal four-digit encoding. A numeric pre-release identifier cannot have leading zeroes; build metadata can, but does not participate in precedence. A dash suffix is interpreted as a pre-release and sorts below the corresponding normal version.
- [Cargo's version field](https://doc.rust-lang.org/cargo/reference/manifest.html#the-version-field) follows SemVer and generally ignores build metadata for resolution. The user's desired display/tag string contains parentheses and is not itself a SemVer version even after stripping the conventional leading `v`; the existing upstream base in `Cargo.toml` can remain valid separately. A local `git check-ref-format` accepted the example tag, but that check does not establish remote-host behavior. [GitHub's guidance](https://docs.github.com/en/get-started/using-git/dealing-with-special-characters-in-branch-and-tag-names) recommends quoting special characters in refs.
- For an example of a separate number, [Android versioning](https://developer.android.com/studio/publish/versioning) uses a monotonic integer `versionCode` independent of the human-facing `versionName`; that is an ecosystem example, not a universal convention. A minimum display width of four can format `20` as `0020` without forcing the counter to stop at 9999. An independent counter cannot derive the user's sample `v0.17.1` → `0171` unless that value is deliberately assigned or releases happen to align.
- The user selected deterministic reversible `1.2.1` encoding: one digit for major (0–9), two for minor (0–99), and one for patch (0–9): `major * 1000 + minor * 10 + patch`, displayed with four digits. It maps `v0.2.0` → `0020`, `v0.17.1` → `0171`, and `v1.2.3` → `1023`; `v0.2.10` and `v0.100.0` are out of range and must not silently collide. This is a project convention, not SemVer's rule.
- A code derived only from the fork version is not a unique build identity: a different upstream base or another build of the same fork version can share it. The full identity and source-commit record remain relevant.
