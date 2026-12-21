# Pane Kitty graphics negotiation

## 1. Scope

A shared pane PTY gives one answer to an application's Kitty graphics query. Each server process owns one session. Client connections may change while the application is running.

## 2. Interfaces

Generation 1 JSON `EndpointClientHello.pane_graphics` is an optional boolean with a false default. `Terminal::set_kitty_query_filter(extern "C" fn() -> bool)` installs synchronous option 42 on new and restored graphics-enabled panes. Keep the frozen binary codecs unchanged.

## 3. Contract

Initial and reconnect handshakes require client graphics enabled, a known supported host terminal and exact positive cell dimensions. The server requires graphics enabled and at least one active shell writer. All active shell writers must support pane graphics. Recompute on connection, removal and surface activation changes. PTY threads read atomic state only on queries. This conservative session-wide intersection includes viewers of different tabs.

## 4. Failure behavior

A missing field, unknown host, missing geometry, mixed viewers or no viewer suppresses the query reply. The device attributes request still receives its normal reply. Server configuration takes effect at startup. When migration copies config.toml, tell users how to apply it to an already running server. Do not stop that server automatically.

## 5. Examples

A direct Kitty terminal can display inline output from a remote endpoint. An older client may connect and disables positive query replies while active. An application that probed before connection may cache a negative answer until restarted.

## 6. Verification

Exercise `kitty_query_filter_suppresses_only_the_query_response`, the frozen generation-one hello, and `pane_graphics_queries_intersect_active_shell_writers`. Check the same PTY before and after a mixed viewer disconnects. Match the queried ID and verify ordinary upload acknowledgments, storage and reset independently.

## 7. Common error and correction

Using `direct_graphics` as evidence of pane output conflates file access with inline drawing. Use `pane_graphics` for queries and keep Workspace previews and shared-file eligibility independent.
