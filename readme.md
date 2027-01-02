<h1 align="center">Herdr</h1>

<p align="center">A terminal workspace for coding with AI agents.</p>

<p align="center">All you need is a terminal for the client and OpenSSH for remote access.</p>

- Run an agent in one pane and watch its Git diff update in another.
- Open a file from the agent’s output, make a quick edit, and keep the conversation in view.
- Use the same workflow on your machine or over SSH.

<p align="center"><a href="https://github.com/sparkuru/herdr/releases">Download this fork</a> · <a href="#build">Build from source</a> · <a href="#commands">Command reference</a></p>

![Codex reviewing SSH session discovery beside a live Git diff in Herdr](./docs/screenshots/01-overview.png)

<h2 align="center">quick start</h2>

Download the binary for your platform from [Releases](https://github.com/sparkuru/herdr/releases) and put it on your `PATH` as `herdr`. The upstream installer gives you a different build.

Start Herdr in your project directory.

```sh
herdr
```

Or connect to a machine in your SSH config.

```sh
## with alias, replace `dev` with your host alias.
herdr --remote dev

## with user and host just like ssh
herdr --remote dev@192.168.1.1
```

<h2 align="center">workspace</h2>

<h3 align="center">terminals &amp; agents</h3>

Group projects into spaces and use tabs and split panes to keep shells, agents, and long-running commands together. The sidebar shows which agents need attention. If Codex asks a question while it continues working, the question indicator stays visible.

![The Agents sidebar tracks four Codex sessions across the backend, review, doc, and done tabs](./docs/screenshots/02-agents.png)

Move tabs between workspaces or open **Background** to check on work you’ve tucked away. Choose a theme in **Settings**.

| Pending Codex question | Theme preview |
| :---: | :---: |
| [![A question indicator in the sidebar points to a choice waiting for an answer in Codex](./docs/screenshots/03-question.png)](./docs/screenshots/03-question.png) | [![Theme gallery with color palettes and a preview of the selected theme](./docs/screenshots/12-themes.png)](./docs/screenshots/12-themes.png) |

<h3 align="center">files &amp; editor</h3>

Browse the file tree, search across the project, or hold **Ctrl** and click a file link in shell or agent output. Preview highlighted code, rendered Markdown, and PNG or JPEG images.

![Rust source open in a split editor alongside the Codex explanation](./docs/screenshots/04-editor.png)

Once you split the reader, files opened from **Files**, **Git**, search results, and terminal links use the most recently active editor in that tab.

- Double-click an editor tab to keep it open while you preview other files.
- Select several files and drag them onto **Open beside** to open them together.
- Drag a tab between editors to compare files side by side.
- Press **Ctrl+S** to save a writable text file. Both the original and saved file must fit within 64 KiB.

| Open three files in tabs | Insert paths into a prompt |
| :---: | :---: |
| [![Dragging three files from Files onto the Open beside target](./docs/screenshots/05-a-open-beside.png)](./docs/screenshots/05-a-open-beside.png) | [![Paths from the selected files inserted into the Codex prompt](./docs/screenshots/05-b-insert-paths.png)](./docs/screenshots/05-b-insert-paths.png) |

| Image and Markdown previews | Jump to a search result |
| :---: | :---: |
| [![An image and a rendered Markdown checklist open next to Codex](./docs/screenshots/06-previews.png)](./docs/screenshots/06-previews.png) | [![An EndpointProbe search result opens the matching Rust source in the editor](./docs/screenshots/07-search.png)](./docs/screenshots/07-search.png) |

<h3 align="center">live Git diffs</h3>

Review staged and unstaged changes alongside the command that produced them. Diffs are read-only. On supported servers, visible diffs and unmodified text refresh as files change. If you have unsaved edits, Herdr keeps your draft and warns you about conflicting changes on disk.

<h3 align="center">notes</h3>

Use **Global** for reminders across projects, **Workspace** for project decisions, and **Tab** for the next steps in a particular task. Keep notes open alongside the editor and drag files into a note to insert their paths.

Notes save automatically after a short pause. Press **Ctrl+S** to save immediately and check for **Saved** before disconnecting.

![Workspace notes with an SSH review checklist beside the Codex conversation](./docs/screenshots/09-notes.png)

<h2 align="center">remote</h2>

Herdr uses your SSH configuration. To check a host without starting the remote Herdr server, run this from a local terminal.

```sh
herdr --remote dev status
```

The native workspace uses the remote server to browse files, search, and inspect Git changes. Available actions depend on the server’s capabilities. Local plugins run on the client. If the server is stopped, connect first and check status again from another terminal to see its capabilities.

<h3 align="center">transfers &amp; ports</h3>

Use **Transfers** to review the destination and upload or download files. Dragging a file into a note or editable text inserts its path and leaves the file on its original machine.

| Download from the remote workspace | Find the file locally |
| :---: | :---: |
| [![The Transfers panel lists three downloaded files](./docs/screenshots/11-a-transfers.png)](./docs/screenshots/11-a-transfers.png) | [![A downloaded file in the local file manager](./docs/screenshots/11-b-download.png)](./docs/screenshots/11-b-download.png) |

To reach a development server listening on port 3000 on `dev`, forward a local port.

```sh
herdr --remote dev ports 3000:3000
```

Open `http://localhost:3000` locally. Keep the forwarding command running while you use the tunnel.

![The Ports dialog forwarding remote port 3000 to localhost on the same port](./docs/screenshots/11-c-ports.png)

<h2 align="center">sessions &amp; workgroups</h2>

A **session** holds your running terminals. A **workgroup** saves connection details and a tab layout locally.

With your remote session running, save a workgroup called `web` from another local terminal.

```sh
herdr --remote dev workgroup save web
```

Next time, reconnect to the saved session.

```sh
herdr workgroup open web
```

You can also recreate the saved layout in a new tab.

```sh
herdr --remote dev workgroup restore web --new-tab
```

Restoring a layout creates new panes. It cannot bring back a terminated process or an unsaved editor draft. For a server upgrade, live handoff can keep running processes alive when the server and its panes support it.

<h2 align="center">commands</h2>

| Command | What it does |
| --- | --- |
| `herdr` | Open the default session |
| `herdr --session review` | Start or attach to a session named `review` |
| `herdr tab list` | List tabs in the session |
| `herdr pane list` | List terminal panes |
| `herdr --remote dev` | Connect to an SSH host |
| `herdr --remote dev status` | Check the remote server without starting it |
| `herdr --remote dev ports 3000:3000` | Forward local port 3000 to remote port 3000 |
| `herdr workgroup show web` | Inspect a saved workgroup |
| `herdr workgroup open web` | Reconnect using a saved workgroup |

<h2 align="center">build</h2>

On Linux x86_64, install Git and Docker. The first `./hako setup` downloads the build tools.

```sh
git clone https://github.com/sparkuru/herdr.git herdr
cd herdr
./hako setup
./hako just build
./target/release/herdr --version
./target/release/herdr
```

- [macOS and Windows builds](./docs/fork-release.md#native-builds)
- [Offline bundles and remote deployment](./docs/fork-release.md#offline-full-package)
- [Build and distribution notes](./docs/fork-release.md#build-identity-and-distribution)

<h2 align="center">about this fork</h2>

This personal fork is based on [herdrdev/herdr](https://github.com/herdrdev/herdr) v0.9.5.

It adds a docked workspace, split editors, live change review, and tools for working across SSH sessions.

See the [upstream README](./herdr-README.md) for the original project.

Automatic and manual application self-updates are disabled. To upgrade, replace the binary with a newer build from [this fork’s releases](https://github.com/sparkuru/herdr/releases).

<h2 align="center">license</h2>

[Apache License 2.0](./LICENSE)
