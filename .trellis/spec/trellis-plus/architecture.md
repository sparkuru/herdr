# Herdr Architecture and Code Examples

`Cargo.toml` defines the root `herdr` application and `crates/ghostty-vt` workspace member. Trellis 0.6.17 currently discovers only `ghostty-vt` as its default package; that discovery is not the scope of this project. Read this shared policy for root application tasks too. The generated `ghostty-vt/backend` spec remains scaffolded, so use these actual source references and the full rules in `AGENTS.md` rather than assuming its placeholders describe the code.

## Boundaries

- Keep application data separate from terminal runtime: inspect `src/app/state.rs`, `src/app/runtime.rs` and `src/terminal/` before changing their interaction. Use the real state constructors in tests when PTYs are unnecessary.
- Compute view state before drawing. `src/ui.rs` contains `compute_view_with_runtime_registry` and `compute_view_internal`; UI helpers such as `src/ui/panes.rs` and `src/ui/tab_surface.rs` render from their inputs. Preserve the state/render boundary and existing mouse-first interactions.
- Put substantial OS behavior in `src/platform/` and gate platform-specific imports and functions. Runtime facts belong on the server/API path; TUI selection, layout and presentation remain client-local. Treat the stable endpoint codecs and published method shapes as compatibility contracts.
- For render, resize, PTY, detection and frame-fanout changes, account for frequency multiplied by panes and clients. Preserve hidden-pane and retained-render exits; use `just bench-render-scale` where the project rules require scaling evidence.

## `ghostty-vt` examples

- `crates/ghostty-vt/src/lib.rs` defines `Error`, implements `Display` and `std::error::Error`, and converts `ffi::GhosttyResult` through `GhosttyResultExt::into_result`. Follow the existing `Result` path instead of adding production `unwrap()` calls.
- The same file's `Terminal::new`, `Terminal::resize` and screen accessors show the wrapper's owned terminal and FFI boundary. Its `terminal_and_render_state_smoke_test`, `active_screen_and_cursor_visibility_contract` and `borrowed_screen_row_cells_match_owned_cells` tests illustrate behavior and ownership checks against the real wrapper.
- `crates/ghostty-vt/build.rs` selects a target, invokes the vendored Zig build and reports the required Zig version on failure. Preserve `vendor/libghostty-vt.patches.md` and the corresponding patch files when changing vendored behavior.

For other code, consult neighboring modules and unit tests before deciding on a pattern. Rust logging uses `tracing`, and production code must not introduce `unwrap()`; see the universal conventions in `AGENTS.md` for exceptions and platform rules. There is no project-wide database convention established by the generated scaffold.
