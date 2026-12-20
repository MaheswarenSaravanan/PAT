<div align="center">

# PAT — Personal Activity Tracker

**Log your day from the terminal. Understand it in the browser. Own your data.**

[![CI](https://github.com/MaheswarenSaravanan/PAT/actions/workflows/ci.yml/badge.svg)](https://github.com/MaheswarenSaravanan/PAT/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/MaheswarenSaravanan/PAT)](https://github.com/MaheswarenSaravanan/PAT/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20macOS-lightgrey)

Cross-platform, CLI-first, TUI-powered personal activity tracker.
**One binary. Local-first. Embedded SQLite. Local semantic search. Zero accounts, zero telemetry, zero cloud.**

</div>

---

PAT tracks **what you did, when, and with whom** — one activity at a time, one session per day —
from a keyboard-fast terminal UI, then serves a polished local web dashboard for timeline,
analytics, todos, notes, and **semantic search over everything you've written**.
Everything lives in a single SQLite file on your machine; the web dashboard binds to `127.0.0.1`
only and makes **no external network requests** (no CDNs, no fonts, no analytics).

Built from [`initial_specification_doc.md`](initial_specification_doc.md) — every spec behavior is
covered by a test or a scripted verification.

## Table of contents

- [Why PAT?](#why-pat)
- [Features](#features)
- [Core model](#core-model)
- [Install](#install)
- [Quick start](#quick-start)
- [Usage](#usage)
  - [CLI reference](#cli-reference)
  - [Terminal UI (TUI)](#terminal-ui-tui)
  - [Web dashboard](#web-dashboard)
  - [REST API](#rest-api)
- [Semantic search](#semantic-search)
- [Configuration](#configuration)
- [Data & storage](#data--storage)
- [Architecture](#architecture)
- [Design decisions](#design-decisions-where-the-spec-was-silent)
- [Development](#development)
- [Troubleshooting](#troubleshooting)
- [Credits & license](#credits--license)

---

## Why PAT?

Most time trackers are either cloud services that own your data or spreadsheets that demand
discipline. PAT takes a third path:

- **Local-first & private.** The database is a single SQLite file in your OS data directory.
  The dashboard server binds to `127.0.0.1` only, serves embedded assets with no external
  requests, and semantic search runs a local embedding model — your history never leaves your machine.
- **Single binary, zero daemon.** CLI, TUI, web dashboard, REST API, and frontend assets all ship
  in one executable (assets embedded via `rust-embed`). The core never needs a background service;
  the dashboard is an optional detached process you start and stop yourself.
- **Instant logging.** The TUI is built for 3–4 keystrokes per entry, with configurable templates
  for one-keystroke logging of recurring activities. Startup is instant because heavy work
  (embedding) happens in the dashboard's background worker, never in the CLI.
- **Search that understands meaning.** "call with Alice about the invoice" finds notes about
  "billing discussion" — local MiniLM embeddings + sqlite-vec vector search over activities,
  todos, and notes alike.
- **Spec-driven quality.** Built from a written specification; 56 automated tests plus CI on
  Windows, Linux, and macOS (tests + `clippy -D warnings`) on every push.

## Features

### Tracking

- Single-activity model with automatic start/end chaining — saving a new activity closes the previous one.
- Day-level sessions: at most one start/end per calendar day; untouched days read as **Leave** days.
- Participants with **fuzzy autocomplete** from names you've used before (keeps analytics consistent).
- Optional one-line descriptions, backfilled later if skipped.
- Recovery prompts: forgot-to-end-yesterday and missing-description are handled at next startup.

### Terminal (TUI)

- Category → participants → description flow in `↑/↓` / `j k` + `Enter`, with `Esc` to back out.
- **Templates**: name + category + participants (+ optional default description) configured once,
  logged in one keystroke thereafter.
- Built-in `end` category closes the day without extra fields.
- `pat setup` manages categories, templates, and the database location from inside the TUI.

### Web dashboard (`pat server start`)

Five hash-routed pages, one design language (raised 3D tiles, indigo accent, WCAG-audited
palette, automatic light/dark via `prefers-color-scheme`, responsive rail→top-bar layout):

| Page | What it does |
|---|---|
| **Dashboard** | Today at a glance: stat cards, "Right now" status, today-so-far summary, color-coded day timeline (click a block to edit), today's activity list. |
| **Analytics** | Date range + participant filters, range summary cards, daily timeline, daily-hours trend chart, insights (busiest day, longest session, …), category & time breakdown, collaborator ranking (click to filter). |
| **Todo** | Add / complete / reopen / delete todos. **Completing stamps the completion time next to the add time** — every finished item keeps its start and end. |
| **Notes** | Google-Keep-style: a big "Take a note…" composer that expands while you write; notes are portrait tiles in a dynamic grid, labeled with their #id and timestamps; click a note to open a full-size reader; filter the grid by text or #id; search hits highlight the note you clicked. |
| **Search** | Semantic search over activity descriptions, todos, and notes — results tagged by kind and ranked by similarity, with an animated star-border on the search bar. |

Plus: a full activity editor modal (edit any field independently — no cascading), participant
filtering that dims/highlights timeline blocks, and a zero-dependency frontend (vanilla
JS/CSS/HTML, no build step, no external requests).

### Semantic search

Local embeddings (all-MiniLM-L6-v2, 384-dim) stored in SQLite via `sqlite-vec`, cosine-similarity
search across **activities, todos, and notes** in one ranked result list. The ~80 MB model
downloads once on first use and is then fully offline.

## Core model

The tracker's behavior follows three rules from the spec:

1. **Single activity** — only one activity is active at a time (no parallel tracking).
2. **1 day = 1 session** — at most one start/end per calendar day. Days with no entries are
   **Leave / Off** days and appear blank on the timeline.
3. **Local-first, zero-daemon core** — the CLI/TUI writes directly to the embedded SQLite
   database. The web dashboard is an optional convenience, never a requirement.

Supporting rules:

- `start` and `end` are **system-reserved** category names (`start` is an internal day-marker,
  `end` closes the day from the category list).
- Timestamps are local-time RFC-3339; the system clock stamps every save.
- **Hours count only closed activities** (an open session contributes nothing yet).
- Each participant gets **full credit** for a shared activity (a two-person meeting counts for both).

## Install

Prebuilt binaries (no Rust toolchain needed) are on
[GitHub Releases](https://github.com/MaheswarenSaravanan/PAT/releases/latest).

**One-line installer** (latest release, installs to `~/.local/bin`):

```bash
bash <(curl -sL https://raw.githubusercontent.com/MaheswarenSaravanan/PAT/main/scripts/install.sh)
```

**macOS** (Apple Silicon):

```bash
tar -xzf pat-macos-*.tar.gz
sudo mv pat /usr/local/bin/
xattr -d com.apple.quarantine /usr/local/bin/pat 2>/dev/null || true  # unsigned build
pat --version
```

**Linux** (x86_64):

```bash
sudo dpkg -i pat_*_amd64.deb        # Debian/Ubuntu
sudo rpm -i pat-*.rpm               # Fedora/RHEL/SUSE (if published)
# or any distro:
tar -xzf pat-linux-x64.tar.gz && sudo mv pat /usr/local/bin/
```

**Windows** (x64): unzip `pat-windows-x64.zip`, then run `pat.exe` or add its folder to `PATH`.
SmartScreen may warn on first run (unsigned build): *More info → Run anyway*.

> **First run:** semantic search downloads a ~80 MB embedding model once (needs internet);
> everything else works fully offline. The dashboard and CLI never require the network.

### Build from source

Requires a stable Rust toolchain (2024 edition):

```bash
git clone https://github.com/MaheswarenSaravanan/PAT.git
cd PAT
cargo build --release
# binary: target/release/pat
# (optionally copy it into your PATH, e.g. /usr/local/bin or ~/.local/bin)
```

## Quick start

```bash
pat                  # log your first activity (category → participants → description)
pat                  # again later — it chains automatically and closes the previous one
pat setup            # (optional) customize categories or add one-keystroke templates
pat server start     # open the dashboard at http://127.0.0.1:3000
```

## Usage

### CLI reference

| Command | Behavior |
|---|---|
| `pat` | Interactive TUI: log a new activity (or end the day). |
| `pat setup` | TUI: manage categories, templates, and the database folder. |
| `pat server start [--port <PORT>] [--no-browser]` | Start the web dashboard detached (port: `--port`, else `port` from `config.toml`, else `3000`), print URL, open browser. |
| `pat server stop` | Gracefully stop the dashboard (database and CLI unaffected). |
| `pat --version` / `pat --help` | Version / help. |

### Terminal UI (TUI)

**Startup checks** (run before the main form):

1. **Forgot-to-end recovery** — if a previous day's session was never ended, PAT prompts for its
   end time (`HH:MM`), closes it, and continues.
2. **Smart description backfill** — if today's latest activity has no description, PAT offers a
   one-line note (Enter to skip). A skipped note is offered again on the next `pat` run until filled.
3. **Auto-start** — the first activity of the day automatically becomes the day's `start`.

**Main flow:**

1. **Template** (only when templates are configured) — first option is **Skip** (normal category
   selection). Choosing a template fixes its category + participants and jumps to the description
   step (pre-filled when the template has a default description).
2. **Category** (built-in `end` closes the day) → **Participants** (optional, fuzzy autocomplete)
   → **Description** (optional) → saved with the current local timestamp. Saving closes the
   previous activity of the same day.

**Keys:** `↑/↓` or `j/k` navigate · `Enter` confirm · `Esc` back/cancel · `Tab` accept suggestion ·
`Ctrl-C` quit.

**Setup TUI** (`pat setup`): add/rename/delete categories (`start`/`end` are reserved), manage
**templates** (name, category, participants, optional default description), and move the database
to another folder (an existing `pat.db` can be moved or left behind for a fresh start).

### Web dashboard

`pat server start` serves the dashboard (assets embedded via `rust-embed`, served with
`Cache-Control: no-store` so updates always reach your browser). Pages are hash-routed:
`/#dashboard`, `/#analytics`, `/#todo`, `/#notes`, `/#search`.

- **Dashboard** — today's stat cards, current-activity status ("Right now"), today-so-far summary,
  and the day timeline: one row per day, time blocks color-coded by category, Leave days blank.
  Click any block to open the editor.
- **Analytics** — from/to date pickers with 7-day / 30-day / this-month presets, a participant
  filter (dims non-matching blocks), range summary cards, the full daily timeline, a daily-hours
  trend chart, insights, category & time breakdown bars, and collaborator time rankings.
- **Todo** — add todos, tick them off. Completing stamps `completed_at` (the add time stays),
  reopening clears it; the row shows *added … · completed … (took …)*. Todos are web-only by
  design (the TUI stays minimal).
- **Notes** — a Keep-style composer ("Take a note…") that expands while you write, with the Save
  button appearing as soon as there's content; saved notes become portrait tiles in a dynamic
  grid, each labeled with its #id and timestamps. Click a note to open a full-size reader modal
  (Edit jumps to inline editing); the filter bar narrows the grid by text or `#id`; semantic
  search hits navigate here and ring the note you clicked.
- **Search** — type naturally; results from activities, todos, and notes are merged and ranked by
  similarity (score shown per hit). Activity hits open the editor; todo/note hits jump to their page.
- **Activity editor** — category, participants, description, start, and end can each be edited
  independently; validation mirrors the CLI rules (no end-before-start, etc.).

Both themes (light/dark) follow your OS appearance; every text token pair is WCAG-audited
(≥ 4.5:1). The layout collapses the sidebar to a top bar under 900px.

### REST API

The dashboard's JSON API (all responses `Cache-Control: no-store`; the server listens on
`127.0.0.1` only):

| Method & path | Purpose |
|---|---|
| `GET /api/activities?from=<date>&to=<date>` | Activities in range (RFC-3339 dates). |
| `PUT /api/activities/{id}` | Update fields (validated: end ≥ start, same-day rules preserved). |
| `GET /api/todos` · `POST /api/todos` | List todos / create one (`{"content": "…"}` → `201` with server-stamped `created_at`). |
| `PATCH /api/todos/{id}` | Toggle completion (`{"completed": true\|false}`) — stamps/clears `completed_at`. |
| `DELETE /api/todos/{id}` | Delete todo (and its embedding vector). |
| `GET /api/notes` · `POST /api/notes` | List notes / create one. |
| `PUT /api/notes/{id}` | Edit content (bumps `updated_at`, queues re-embedding). |
| `DELETE /api/notes/{id}` | Delete note (and its embedding vector). |
| `GET /api/categories` | Configured categories. |
| `GET /api/participants` | Distinct participant names seen so far. |
| `GET /api/stats?from=<date>&to=<date>` | Range summary: totals, per-category minutes. |
| `GET /api/collaborators?from=<date>&to=<date>` | Minutes per participant, ranked. |
| `GET /api/search?q=<text>&limit=<n>` | Semantic hits, best first: `{"kind": "activity"\|"todo"\|"note", "score": 0.93, …}` (`limit` defaults to 10). |

## Semantic search

PAT embeds text locally with **all-MiniLM-L6-v2** (384-dim, via `fastembed`) and stores vectors in
SQLite with **`sqlite-vec`** (`vec0` virtual tables, cosine distance). The pipeline:

```
  pat (TUI/CLI)                    pat.db (SQLite)                     browser
  ────────────────────       ─────────────────────────────       ──────────────────
  writes rows instantly ───▶ activities / todos / notes     ◀──  /api/search
  (no model, no wait)        embedding_status: 'pending'          │
                             │                                     │
                             ▼                                     ▼
                    background worker (server,          embed query ──▶ vec0 MATCH k
                    every 30 s): pending rows ──▶                │    per table ──▶ merge
                    MiniLM ──▶ vec0 tables (cosine)             ▼
                                                        ranked hits (1 − distance)
```

Design notes:

- **Lazy embedding.** The CLI/TUI never loads the model — startup stays instant. The server's
  worker embeds pending rows every 30 s and marks them `indexed`. New todos/notes are searchable
  within one cycle; note edits reset to `pending` and get re-embedded automatically.
- **One ranked list.** Activity, todo, and note vectors are compared with the same model and
  metric, so scores are directly comparable; hits are merged, sorted, and tagged by kind.
- **No orphans.** Deleting a todo/note deletes its vector in the same transaction.
- **First run** downloads the model once (~80 MB); after that everything is offline. The model
  lives in the OS cache directory managed by `fastembed`.

## Configuration

`config.toml` (all keys optional) in the OS config directory:

```toml
# db_path = "/some/where/pat.db"   # override the database location
categories = ["work", "call", "meeting", "break", "gym"]   # default set
port = 3000                        # default dashboard port

# One-keystroke logging presets — first screen of the main TUI ("Skip" is always first)
[[templates]]
name = "daily standup"
category = "call"
participants = "Alice, Bob"
description = "morning sync"       # optional default description
```

| Key | Default | Meaning |
|---|---|---|
| `db_path` | OS data dir + `pat.db` | Override the database location. |
| `categories` | `work, call, meeting, break, gym` | Selectable categories (`start`/`end` reserved). |
| `port` | `3000` | Dashboard port. |
| `templates` | *(none)* | Logging presets offered in the TUI. |

Templates are also manageable from `pat setup` (validation: unique non-empty name, category not
system-reserved).

## Data & storage

| | Config | Database |
|---|---|---|
| Linux | `~/.config/pat/config.toml` | `~/.local/share/pat/pat.db` |
| macOS | `~/Library/Application Support/pat/config.toml` | `~/Library/Application Support/pat/pat.db` |
| Windows | `%APPDATA%\pat\config.toml` | `%APPDATA%\pat\pat.db` |

- The database is a single **SQLite file in WAL mode** — activities, todos, notes, and all
  embedding vectors live together; **backing up = copying the file**.
- Schema migrations are version-gated (`PRAGMA user_version`, currently `2`) and idempotent —
  old databases upgrade automatically on next open.
- Moving the database: `pat setup` → database folder (move the existing file or start fresh).

## Architecture

One Rust binary, five concerns:

```
PAT/
├── src/
│   ├── main.rs · lib.rs        # entry + module wiring
│   ├── cli.rs                  # clap commands (pat / setup / server)
│   ├── config.rs               # config.toml, OS paths, reserved categories
│   ├── db/
│   │   ├── mod.rs              # open, sqlite-vec registration, versioned migrations
│   │   ├── activities.rs       # day/session rules + activity CRUD
│   │   └── items.rs            # todo/note CRUD + embedding lifecycle
│   ├── embedding.rs            # MiniLM worker + vector search (3 kinds)
│   ├── fuzzy.rs                # participant autocomplete (subsequence ranking)
│   ├── tui/mod.rs              # ratatui main + setup screens
│   ├── server/
│   │   ├── mod.rs              # detached daemon, pid file, 30 s worker loop
│   │   └── api.rs              # axum REST + rust-embed asset serving
│   └── frontend/               # dashboard (embedded at compile time)
│       ├── index.html          # 5 hash-routed views
│       ├── app.js              # vanilla JS: loaders, renderers, editor modal
│       ├── style.css           # design tokens, raised tiles, both themes
│       └── star-border.js      # search-bar light animation
├── tests/cli_parse.rs          # CLI parsing integration tests
├── scripts/install.sh          # one-line installer (latest release)
├── .github/workflows/          # ci.yml (3-OS test + clippy) · release.yml (build matrix)
└── initial_specification_doc.md
```

Key properties:

- **Server daemon** — `pat server start` spawns a detached child (process-group isolation on
  Unix, `DETACHED_PROCESS` on Windows), writes a pid file in the data dir, and binds
  `127.0.0.1` only. `pat server stop` sends SIGTERM/`taskkill` and cleans up; the database and
  CLI are unaffected either way.
- **Assets are compile-time embedded** (`rust-embed`) — the release binary *is* the dashboard;
  no static folder to deploy, and asset responses send `no-store` so browsers never serve stale UI.
- **Frontend is vanilla** — no framework, no bundler, no external requests; the design system is
  plain CSS custom properties (semantic tokens per theme).

## Design decisions (where the spec was silent)

1. Ending the day updates the open activity (`end_time`, `is_day_end=1`); no separate `end` row.
2. Categories live in `config.toml`; `start`/`end` are reserved (`start` is never selectable —
   it's an internal day marker).
3. A new activity closes the previous one only if same calendar day; cross-day open sessions are
   left for the startup recovery prompt.
4. Timestamps are local-time RFC-3339; hours count only closed activities; each participant gets
   full credit for shared activities.
5. **Todo & Notes are web-only** — the feature set (completion stamps, inline note editing,
   masonry grid) belongs in the dashboard; the TUI stays a minimal logging surface.
6. **Completion stamps the latest completion** — reopening clears `completed_at`, re-completing
   stamps a fresh time (the stored stamp is always "when it was last finished").
7. **Deletes clean up vectors** — todo/note deletion removes the embedding row in the same call;
   orphans are impossible by construction (and tested).
8. **Dashboard UI** — raised-tile surfaces with directional shadows (no borders), a WCAG-audited
   token palette in both themes, and motion kept restrained (decorative effects are opt-in).

## Development

```bash
cargo test                          # 56 tests: CLI parse, config, db rules, items, fuzzy, API, TUI helpers
cargo test -- --ignored             # + embedding model tests (downloads the model on first run)
cargo clippy --all-targets          # clean under -D warnings (as CI enforces)
```

CI (`.github/workflows/ci.yml`) runs tests + clippy on **ubuntu-latest, windows-latest, and
macos-latest** for every push to `main` and every PR. Releases (`.github/workflows/release.yml`)
build the Windows/Linux/macOS-arm64 matrix on `v*` tags.

**Frontend dev loop** (important): dashboard assets are embedded at *compile* time — after any
edit under `src/frontend/`:

```bash
cargo build --release
./target/release/pat server stop
./target/release/pat server start --no-browser
```

…then verify with a cache-buster URL (`http://127.0.0.1:3000/?v=N`) — browsers are otherwise
free to reuse old asset copies.

Repo layout: see the tree under [Architecture](#architecture). Contributions: open an issue or
PR against `main`; keep `cargo test` and `cargo clippy --all-targets -- -D warnings` green.

## Troubleshooting

| Symptom | Fix |
|---|---|
| First search is slow / "downloads model" | Normal — the ~80 MB embedding model downloads once, then everything is offline. |
| `cannot bind 127.0.0.1:3000 (already running?)` | A dashboard is already up (or the port is taken): `pat server stop`, or start with `--port <other>`. |
| Dashboard looks unchanged after an update | Hard-refresh (`Cmd/Ctrl+Shift+R`) or open `/?v=<n>` — assets are served `no-store`, but an old tab can hold stale copies. |
| macOS: "can't be opened because the developer cannot be verified" | Unsigned build: `xattr -d com.apple.quarantine /path/to/pat`. |
| Windows SmartScreen warning | Unsigned build: *More info → Run anyway*. |
| "Your previous session was not ended…" prompt | You left a day's activity open; enter the end time (`HH:MM`) once and PAT closes it. |
| A todo/note I just added isn't findable in search yet | The worker indexes new rows within ~30 s of server start. |
| Where is my data? | See [Data & storage](#data--storage) — one `pat.db` file; copy it to back up. |

## Credits & license

- Built from [`initial_specification_doc.md`](initial_specification_doc.md); spec conformance is
  enforced by the test suite.
- Semantic search: [fastembed](https://github.com/qdrant/fastembed) (all-MiniLM-L6-v2) +
  [sqlite-vec](https://github.com/sqlite-vector/sqlite-vec). TUI: [ratatui](https://github.com/ratatui/ratatui).
  Server: [axum](https://github.com/tokio-rs/axum). Storage: [rusqlite](https://github.com/rusqlite/rusqlite) (bundled SQLite).
- The search bar's star-border animation is a vanilla-JS port of
  [React Bits](https://reactbits.dev/)' `StarBorder` component.
- **License:** [MIT](LICENSE) © 2026 Maheswaren Saravanan.