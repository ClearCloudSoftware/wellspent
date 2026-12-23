# agent-stats

A Mac app that shows monthly usage statistics for Claude Code and OpenCode: token usage, active hours, sessions and estimated cost, overall and per project.

Claude Code deletes its transcripts after a while. agent-stats keeps the monthly totals, so your history can go back for years. It stores no conversation text and sends nothing over the network.

## Install

You need macOS 14.5 or later and [Rust](https://rustup.rs) 1.89 or later. In this folder, run:

```sh
cargo install --locked --path .
agent-stats install-app
```

The second command puts **Agent Stats** in your Applications folder. The app is made on your own Mac, so macOS opens it without an Apple signature. To update it later, quit the app and run both commands again.

**If you use Claude Code, check how long it keeps your transcripts.** It deletes them after 30 days unless you change that. In a month with 31 days, the first day is then gone before the month is complete. To prevent that, add this to `~/.claude/settings.json`:

```json
"cleanupPeriodDays": 60
```

The app shows a warning while the limit is below 45 days.

## Open the app

Open **Agent Stats** from your Applications folder or with Spotlight. Or run this in the terminal, from any folder:

```sh
agent-stats
```

The app shows the numbers from the last update right away and then updates them. It updates again when you press ⌘R, or when you come back to it after more than a minute.

At the top are your totals across all months. Click one of them to choose what the grid below shows: a row for every project, a column for every month, and a stronger orange where you used more. Click a month to see its numbers, or point at a cell to see just that one. The app starts with all agents together, and the switch in the title bar shows only one of them.

If you have projects in your Desktop, Documents or Downloads folder, macOS may ask whether Agent Stats can access it. The app only looks up which git repository each project belongs to. Without access, a new project there counts as a folder and not as a repository.

## Other commands

| Command | What it does |
|---|---|
| `agent-stats install-app` | Puts the app in your Applications folder. To use another folder, add it to the command. |
| `agent-stats update` | Updates the history without opening the app |
| `agent-stats daily on` | Updates every day in the background |
| `agent-stats daily off` | Stops the background updates |

Usage can only be counted while its transcripts exist, so turn on the daily update or open the app every week or two.

## What the numbers mean

- **Token usage** is input, output and cache writes. Cache reads are shown separately, because they are earlier context read again at a fraction of the price.
- **Active hours** is the time in which at least one session was working, so agents that run at the same time count once. Pauses longer than 15 minutes don't count.
- **Sessions** are conversations with at least one reply. A session counts in every month it was active, so the total across all months counts some of them more than once.
- **Estimated cost** is what the tokens would cost at API list prices, not what a subscription costs. Web search fees are not included. For OpenCode it is the price OpenCode recorded, which is $0 for models on your own computer, free models and subscription logins.
- **Projects** are the git repositories your sessions started in, or the folders if they are not in a repository.

The exact definitions are in [GLOSSARY.md](GLOSSARY.md).

## Files

agent-stats reads `~/.claude/projects` and `~/.local/share/opencode/opencode.db`, and never changes them. It writes these files:

- **History:** `~/Library/Application Support/agent-stats/history.json`. It is the only record of months whose transcripts are gone, so include it in your backups. The version before the last change is kept beside it as `history.previous.json`.
- **Last update:** `~/Library/Caches/agent-stats/report.json`. The app shows it until it has newer numbers.
- **Errors from the daily update:** `~/Library/Logs/agent-stats.log`

macOS also remembers the size of the window and keeps a cache for the app, both under the name `agent-stats.app`.

## Add or change a price

OpenCode records its own prices. Those for Claude Code are in `src/prices.rs`, and the app names every model that has none. After a change, run both [install](#install) commands again. Months whose transcripts still exist are then recalculated.

## Remove

```sh
agent-stats daily off
cargo uninstall agent-stats
```

Then move Agent Stats from your Applications folder to the Trash. Your history stays until you delete `~/Library/Application Support/agent-stats`.

## Credits

Icons by [Lucide](https://lucide.dev), ISC license.
