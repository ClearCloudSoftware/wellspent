# agent-stats

Monthly usage statistics for Claude Code and OpenCode on macOS: token usage, active hours, sessions and estimated cost, overall and per project.

Claude Code deletes its transcripts after a while. agent-stats keeps the monthly totals, so your history can go back for years. It stores no conversation text and sends nothing over the network.

## Install

You need [Rust](https://rustup.rs). In this folder, run:

```sh
cargo install --locked --path .
```

**If you use Claude Code, check how long it keeps your transcripts.** It deletes them after 30 days unless you change that. In a month with 31 days, the first day is then gone before the month is complete. To prevent that, add this to `~/.claude/settings.json`:

```json
"cleanupPeriodDays": 60
```

The report shows a warning while the limit is below 45 days.

## Open the report

Run this in the terminal, from any folder:

```sh
agent-stats
```

It updates your history first, then opens the report in your browser. At the top are your totals across all months. Click one of them to choose what the grid below shows: a row for every project, a column for every month, and a stronger orange where you used more. Click a month to see its numbers. The report starts with all agents together, and a switch shows only one of them.

## Other commands

| Command | What it does |
|---|---|
| `agent-stats update` | Updates the history and the report without opening it |
| `agent-stats daily on` | Updates every day in the background |
| `agent-stats daily off` | Stops the background updates |

Usage can only be counted while its transcripts exist, so turn on the daily update or run `agent-stats` every week or two.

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
- **Report:** `~/Library/Caches/agent-stats/report.html`
- **Errors from the daily update:** `~/Library/Logs/agent-stats.log`

## Add or change a price

OpenCode records its own prices. Those for Claude Code are in `src/prices.rs`, and the report names every model that has none. Install again after a change. Months whose transcripts still exist are then recalculated.

## Remove

```sh
agent-stats daily off
cargo uninstall agent-stats
```

Your history stays until you delete `~/Library/Application Support/agent-stats`.

## Credits

Icons by [Lucide](https://lucide.dev), ISC license.
