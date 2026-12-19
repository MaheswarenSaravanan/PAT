# PAT — Personal Activity Tracker

Cross-platform (Windows / Linux / macOS), CLI-first, TUI-powered personal activity tracker.
Single binary, local-first (embedded SQLite, no daemon required), with a local web dashboard
and semantic search over your activity descriptions.

Built from [`initial_specification_doc.md`](initial_specification_doc.md); every spec behavior is
covered by a test or a scripted verification (see `.hermes/plans/` for the build plan and its
Spec Conformance Test Matrix).

## Core model

- **Single activity**: only one activity is active at a time.
- **1 day = 1 session**: at most one start/end per calendar day; days with no entries are Leave days.
- **Local-first**: the CLI/TUI writes directly to an embedded SQLite database. No background service needed.

## Install

Prebuilt binaries (no Rust toolchain needed) are on
[GitHub Releases](https://github.com/MaheswarenSaravanan/PAT/releases/latest).

**macOS** (Apple Silicon)
```bash
tar -xzf pat-macos-*.tar.gz
sudo mv pat /usr/local/bin/
xattr -d com.apple.quarantine /usr/local/bin/pat 2>/dev/null || true  # unsigned build
pat --version
```

**Linux** (x86_64)
```bash
sudo dpkg -i pat_*_amd64.deb        # Debian/Ubuntu
sudo rpm -i pat-*.rpm               # Fedora/RHEL/SUSE (if published)
# or any distro:
tar -xzf pat-linux-x64.tar.gz && sudo mv pat /usr/local/bin/
```

**Windows** (x64)
Unzip `pat-windows-x64.zip`, then run `pat.exe` or add its folder to `PATH`.
SmartScreen may warn on first run (unsigned build): *More info → Run anyway*.

**First run:** semantic search downloads a ~80 MB embedding model once
(needs internet); everything else works fully offline.

One-line installer (latest release, installs to `~/.local/bin`):

```bash
bash <(curl -sL https://raw.githubusercontent.com/MaheswarenSaravanan/PAT/main/scripts/install.sh)
```

### Build from source

```bash
cargo build --release
# binary: target/release/pat
# (optionally copy it into your PATH, e.g. /usr/local/bin or ~/.local/bin)
```

## CLI

| Command | Behavior |
|---|---|
| `pat` | Interactive TUI: log a new activity (or end the day) |
| `pat setup` | TUI: manage categories and the database folder |
| `pat server start [--port <PORT>] [--no-browser]` | Start the web dashboard detached (default port 3000), print URL, open browser |
| `pat server stop` | Gracefully stop the dashboard (DB and CLI unaffected) |

### Main TUI flow

1. **Startup checks** — if a previous day's session was never ended, PAT prompts for its end
   time (`HH:MM`); if today's latest activity has no description, PAT offers a one-line note
   (Enter to skip). A skipped note is offered again on the next `pat` run until filled in.
2. **Template** (only when templates are configured) — first option is **Skip** (normal category
   selection). Choosing a template fixes its category + participants and jumps to the description
   step (pre-filled when the template has a default description).
3. **Category** (built-in `end` closes the day) → **Participants** (optional, fuzzy
   autocomplete from names you've used) → **Description** (optional) → saved with the current
   local timestamp. Saving closes the previous activity of the same day.

Keys: `↑/↓` or `j/k` navigate, `Enter` confirm, `Esc` back/cancel, `Tab` accept suggestion,
`Ctrl-C` quit.

### Setup TUI

Add/rename/delete categories (`start` and `end` are system-reserved), manage **templates**
(one-keystroke logging presets: name, category, participants, optional default description),
and move the database to another folder (existing `pat.db` can be moved or left behind for a
fresh start).

## Storage paths

| | Config | Database |
|---|---|---|
| Linux | `~/.config/pat/config.toml` | `~/.local/share/pat/pat.db` |
| macOS | `~/Library/Application Support/pat/config.toml` | `~/Library/Application Support/pat/pat.db` |
| Windows | `%APPDATA%\pat\config.toml` | `%APPDATA%\pat\pat.db` |

`config.toml` (all keys optional):

```toml
# db_path = "/some/where/pat.db"   # override the database location
categories = ["work", "call", "meeting", "break", "gym"]
port = 3000                        # default dashboard port

# One-keystroke logging presets — first screen of the main TUI ("Skip" is always first)
[[templates]]
name = "daily standup"
category = "call"
participants = "Alice, Bob"
description = "morning sync"       # optional default description
```

## Dashboard

`pat server start` serves a single-binary dashboard (assets embedded via rust-embed):

- **Daily timeline** — rows per day, time blocks color-coded by category, Leave days blank,
  participant filter dims/highlights blocks.
- **Category & time breakdown** — total hours + per-category bars for the selected range.
- **Collaborator insights** — time per participant, ranked; click to filter.
- **Todo & Notes** — web-only pages: todos log their add time and completion time
  (completing stamps `completed_at`, reopening clears it); notes support inline editing.
  Both are covered by semantic search. REST: `GET/POST /api/todos`, `PATCH/DELETE /api/todos/{id}`,
  `GET/POST /api/notes`, `PUT/DELETE /api/notes/{id}`.
- **Semantic search** — local embeddings (sqlite-vec + fastembed) over activity descriptions,
  todos, and notes; results tagged by kind and ranked by similarity.
- **Activity editor** — click any block/result to edit fields independently (no cascading).

Descriptions are embedded lazily by a background worker in the server process (30 s cycle),
keeping CLI startup instant.

## Design decisions (where the spec was silent)

1. Ending the day updates the open activity (`end_time`, `is_day_end=1`); no separate `end` row.
2. Categories live in `config.toml`; `start`/`end` are reserved.
3. A new activity closes the previous one only if same calendar day; cross-day open sessions
   are left for the startup recovery prompt.
4. Timestamps are local-time RFC-3339; hours count only closed activities; each participant
   gets full credit for shared activities.

## Development

```bash
cargo test                      # 56 tests: CLI parse, config, db rules, items, fuzzy, API, TUI helpers
cargo test embedding -- --ignored   # embedding model smoke test (downloads model first time)
cargo clippy --all-targets     # clean
```

Layout: `src/cli.rs` (commands), `src/config.rs` (paths/config), `src/db/` (schema + day/session
rules), `src/fuzzy.rs` (participant matching), `src/embedding.rs` (fastembed + sqlite-vec),
`src/tui/` (main + setup screens), `src/server/` (axum API + daemon), `src/frontend/` (dashboard).
