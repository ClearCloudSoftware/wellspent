# Wellspent

**Tokens, hours and money, hopefully well spent.**

A Mac app that shows monthly usage statistics for Claude Code and OpenCode: token usage, active hours, sessions and estimated cost, overall and per project.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/screenshot-dark.png">
  <img src="assets/screenshot-light.png" alt="The Wellspent window. At the top are the totals across all months. Below them is a grid with a row for every project and a column for every month, in a stronger orange where more was used.">
</picture>

<sub>The projects and numbers in this picture are made up.</sub>

Claude Code deletes its transcripts after a while. Wellspent keeps the monthly totals, so your history can go back for years. It stores no conversation text and sends nothing over the network.

## Install

You need macOS 14.5 or later, on Apple silicon or Intel.

1. Download the disk image (`.dmg`) from the [latest release](https://github.com/ClearCloudSoftware/wellspent/releases/latest), open it, and drag **Wellspent** to Applications.
2. Open Wellspent. macOS blocks it the first time, because it isn't registered with Apple. Click **Done**.
3. Open **System Settings > Privacy & Security**, scroll down to **Security**, and click **Open Anyway**. macOS asks for your password and remembers the choice.

To update it later, quit the app and do the same with the newer version.

**If you use Claude Code, check how long it keeps your transcripts.** It deletes them after 30 days unless you change that. In a month with 31 days, the first day is then gone before the month is complete. To prevent that, add this to `~/.claude/settings.json`:

```json
"cleanupPeriodDays": 60
```

The app shows a warning while the limit is below 45 days.

### Build it yourself

With [Rust](https://rustup.rs) 1.89 or later, you can make the app on your own Mac. macOS then opens it without a warning.

```sh
git clone https://github.com/ClearCloudSoftware/wellspent.git
cd wellspent
cargo install --locked --path .
wellspent install-app
```

The last command puts Wellspent in your Applications folder. To update it later, quit the app, run `git pull` in the `wellspent` folder, and then run the last two commands again.

## Open the app

Open **Wellspent** from your Applications folder or with Spotlight. If you built it yourself, you can also run this in the terminal, from any folder:

```sh
wellspent
```

The app shows the numbers from the last update right away and then updates them. It updates again when you press ⌘R, or when you come back to it after more than a minute.

At the top are your totals across all months. Click one of them to choose what the grid below shows: a row for every project, a column for every month, and a stronger orange where you used more. Click a month to see its numbers, or point at a cell to see just that one. The app starts with all agents together, and the switch in the title bar shows only one of them.

If you have projects in your Desktop, Documents or Downloads folder, macOS may ask whether Wellspent can access it. The app only looks up which git repository each project belongs to. Without access, a new project there counts as a folder and not as a repository.

## Other commands

If you downloaded the app, write `/Applications/Wellspent.app/Contents/MacOS/wellspent` instead of `wellspent`.

| Command | What it does |
|---|---|
| `wellspent install-app` | Puts the app in your Applications folder. To use another folder, add it to the command. |
| `wellspent update` | Updates the history without opening the app |
| `wellspent daily on` | Updates every day in the background |
| `wellspent daily off` | Stops the background updates |

Usage can only be counted while its transcripts exist, so turn on the daily update or open the app every week or two.

## What the numbers mean

- **Token usage** is input, output and cache writes. Cache reads are shown separately, because they are earlier context read again at a fraction of the price.
- **Active hours** is the time in which at least one session was working, so agents that run at the same time count once. Pauses longer than 15 minutes don't count.
- **Sessions** are conversations with at least one reply. A session counts in every month it was active, so the total across all months counts some of them more than once.
- **Estimated cost** is what the tokens would cost at API list prices, not what a subscription costs. Web search fees are not included. For OpenCode it is the price OpenCode recorded, which is $0 for models on your own computer, free models and subscription logins.
- **Projects** are the git repositories your sessions started in, or the folders if they are not in a repository.

The exact definitions are in [GLOSSARY.md](GLOSSARY.md).

## Files

Wellspent reads `~/.claude/projects` and `~/.local/share/opencode/opencode.db`, and never changes them. It writes these files:

- **History:** `~/Library/Application Support/wellspent/history.json`. It is the only record of months whose transcripts are gone, so include it in your backups. The version before the last change is kept beside it as `history.previous.json`.
- **Last update:** `~/Library/Caches/wellspent/report.json`. The app shows it until it has newer numbers.
- **Errors from the daily update:** `~/Library/Logs/wellspent.log`

macOS also remembers the size of the window and keeps a cache for the app, both under the name `wellspent.app`.

## Add or change a price

OpenCode records its own prices. Those for Claude Code are in `src/prices.rs`, and the app names every model that has none. After a change, run the last two commands under [Build it yourself](#build-it-yourself) again. Months whose transcripts still exist are then recalculated.

## Remove

If you turned on the daily update, turn it off first with `wellspent daily off`. Then move Wellspent from your Applications folder to the Trash. If you built it yourself, also run `cargo uninstall wellspent`. Your history stays until you delete `~/Library/Application Support/wellspent`.

## License

Wellspent is licensed under the [Apache License 2.0](LICENSE). The icons are from [Lucide](https://lucide.dev), and their licenses are in [NOTICE](NOTICE).
