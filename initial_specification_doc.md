📋 PAT (Personal Activity Tracker) — Technical & Functional Specification

1. 🎯 Overview & Core Principles

PAT is a cross-platform (Windows, Linux, macOS), CLI-first, TUI-powered personal activity tracker written in Rust. It is designed for minimal friction, instant startup, local-first privacy, and rich post-hoc analytics via a local web dashboard.

Single-Activity Model: Only one activity is active at any given time (no parallel tracking).
1 Day = 1 Session: Each calendar day has at most one start and one end event. Days with no logged start/end are treated as Leave / Off days.
Local-First & Zero-Daemon Core: The CLI/TUI writes directly to an embedded local database. No background database service is required for pat to function.

2. 💻 CLI & Subcommand Architecture

Command	Behavior
pat	Opens the interactive TUI to log a new activity (or end the day).
pat setup	Opens the setup TUI to manage custom categories and configure the database folder.
pat server start [--port <PORT>]	Starts the local web dashboard as a detached background process (default port: 3000), prints the URL, and optionally opens the default browser.
pat server stop	Gracefully stops the background web server process without affecting the local database or pat CLI.

3. 🖥️ TUI UX & Internal State Machine

The TUI is built for minimal keystrokes and fast navigation (arrow keys / vim-style j/k, Enter to confirm, Esc to cancel).

A. Startup Checks (Executed before showing the main form)

1. Forgot-to-End Recovery:
   If the most recent activity in the database is from a previous calendar day and has no end_time, PAT prompts:
   "Your previous session ('work' started at 17:30 on 2026-12-17) was not ended. Enter end time (HH:MM):"
   Upon entry, PAT closes that previous session and proceeds to today's flow.
2. Smart Description Backfill:
   If the immediately preceding activity today has an empty description, PAT shows a quick 1-line prompt:
   "Add a note for your previous 'call' (Enter to skip):"
   Saving updates the previous record before logging the new one.
3. Auto-Start:
   If no start exists for today, selecting any category (e.g., work) automatically marks it as the day's start + work.

B. Main pat TUI Flow

1. Select Category: List of user-configured categories + built-in end (which closes the day without requiring participants or description).
2. Participants (Optional): Free-text input with fuzzy autocomplete populated from previously used participant names (ensuring consistent naming for analytics). Leaving it empty denotes a solo activity.
3. Description (Optional): Single-line text input (can be left blank for ad-hoc calls and filled in on the next pat run).
4. Timestamp: Automatically captured from the local system clock. Saving the new activity automatically sets the end_time of the previous activity to now.

C. pat setup TUI Flow

Manage Categories: Add, rename, or delete activity categories (e.g., call, meeting, work, break, gym). start and end are system-reserved and cannot be deleted.
Database Folder: View or change the directory where pat.db is stored (defaults to the standard OS data directory).
  If pat.db already exists at the old path, pat setup prompts to either move the existing database to the new folder or initialize a fresh one.

4. ⚙️ Configuration & Storage Paths

Config File (config.toml): Stored in the standard OS config directory (via directories crate):
  Linux: ~/.config/pat/config.toml
  macOS: ~/Library/Application Support/pat/config.toml
  Windows: %APPDATA%\pat\config.toml
Default Database Location (pat.db):
  Linux: ~/.local/share/pat/pat.db
  macOS: ~/Library/Application Support/pat/pat.db
  Windows: %APPDATA%\pat\pat.db
Runtime Resolution: Both pat and pat server read config.toml on startup to locate pat.db.

5. 🗄️ Database & Semantic Search Architecture

A. Engine & Partitioning

Engine: Embedded SQLite (via rusqlite) + sqlite-vec extension for vector similarity search.
Partitioning: Logical partitioning via indexed year and month columns (e.g., INTEGER columns derived from start_time) for fast range queries without managing separate physical files.

B. Core Schema (activities)

| Column       | Type      | Notes |
| ------------ | --------- | -------- |
| id | INTEGER | PRIMARY KEY	Auto-incrementing ID |
| year | INTEGER | e.g., 2026 (indexed) |
| month | INTEGER | 1–12 (indexed) |
| category | TEXT | Category name |
| participants | TEXT | Comma-separated or JSON array |
| description | TEXT | Nullable |
| start_time | TEXT | ISO-8601 timestamp |
| end_time | TEXT | ISO-8601 timestamp (nullable while active) |
| is_day_start | BOOLEAN | 1 if first activity of the day |
| is_day_end | BOOLEAN | 1 if end marker |
| embedding_status | TEXT | 'pending' or 'indexed' |

C. Lazy Local Embeddings

To keep pat TUI startup under 50ms, pat saves raw text with embedding_status = 'pending' and exits immediately.
When pat server start runs (or when a search is triggered), a background worker uses a lightweight local Rust embedding model (e.g., fastembed with all-MiniLM-L6-v2) to generate vectors for pending descriptions and store them in sqlite-vec.

6. 📊 Web Dashboard & Analytics (pat server)

The local web server serves a clean, responsive dashboard with the following views:

1. 📅 Daily Timeline View:
   Each row represents a calendar day within the selected date range (e.g., Last 7 Days).
   Blocks are plotted horizontally by time of day and color-coded by category.
   Leave Days: Days with no start/end logged appear as empty/blank rows.
   Participant Highlighting: Filtering by a participant dims unrelated blocks and highlights matching activities.
2. 📈 Category & Time Breakdown:
   Total hours worked in the selected date range + pie/bar breakdown by category.
3. 🤝 Collaborator Insights:
   Total time spent with specific participants, ranked by duration, with click-to-filter support.
4. 🔍 Semantic Search:
   Search bar querying sqlite-vec against activity description embeddings.
   Returns matching activities sorted by confidence/similarity score. Clicking any result opens a detail modal/drawer.
5. ✏️ Independent Activity Editor:
   Clicking any activity in the Timeline or Search view allows editing category, participants, description, start_time, and end_time independently (no automatic cascading edits to adjacent activities).

7. 🦀 Recommended Rust Tech Stack

| Layer | Crate / Tool | Purpose |
| ----- | ------------ | ------- |
| CLI Parsing | clap (derive) | Subcommands (setup, server start/stop, --port) |
| Config & Paths | directories, toml, serde | Cross-platform config.toml & DB path resolution |
| TUI | ratatui + crossterm | Cross-platform terminal UI (Windows/Linux/macOS) |
| Database | rusqlite + sqlite-vec | Embedded SQLite + local vector search |
| Embeddings | fastembed | Local, offline ONNX-based text embeddings |
| Web Server | axum + tokio | Fast async HTTP server & REST API |
| Frontend | Embedded HTML/JS (rust-embed) | Single-binary distribution with zero external assets |
| Daemonization | sysinfo / PID file | Cross-platform background process management for server start/stop |