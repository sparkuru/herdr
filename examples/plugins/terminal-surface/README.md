# Terminal Surface Demo

This example is a small terminal plugin for testing the docked plugin host.
It requires Python 3 and uses only the Python standard library on Linux or macOS.

Link the directory to the local Herdr installation:

```sh
herdr plugin link ./examples/plugins/terminal-surface
```

In a local Herdr client, open the global menu and choose **Show plugin panel**.
You can also press the prefix followed by `u` when that key is not assigned to
another action. The default prefix is `Ctrl+B`. If multiple terminal surfaces
are installed, the first enabled, supported entry by plugin and entrypoint ID is
opened. Disable other plugins if you want this demo to be selected.

The panel shows the owning client's Space, Tab, first layout Pane, working
directory, and current surface size. Switch Spaces or Tabs to see the context
update. Use prefix then `Tab` to move focus between the panel and the terminal;
press `q` in the panel to exit. Drag the panel divider to resize it. The host
removes the per-instance context file when the instance closes. This first
version supports text terminal output; plugin images are not displayed.

This example declares `context_mode = "acknowledged"`. After it draws and
flushes each visible context revision, it emits and flushes the matching
`herdr-context-ack-v1` OSC marker. The host waits for this confirmation before
presenting output for the new context. The marker revision is a nonzero `u64`
written as canonical decimal digits without leading zeroes.
