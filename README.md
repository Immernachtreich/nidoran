> [!NOTE]
> **Nidoran 1.0 is here.** Postgres, MySQL, SQLite, Redis and MongoDB in one keyboard-first app for Linux, Windows and Android, now with query notebooks, write previews, watch mode, split view and an optional AI assistant. See [what's new](CHANGELOG.md).
>
> Grab it from [**Releases**](https://github.com/Immernachtreich/nidoran/releases/latest). It keeps itself up to date.

<!-- <CENTERED SECTION FOR GITHUB DISPLAY> -->

<div align="center">

<a href="https://github.com/Immernachtreich/nidoran">
  <img src="packages/ui/assets/logo.svg" alt="Nidoran" width="120" />
</a>

# Nidoran

**A fast, keyboard-first database viewer for your desktop and your phone.**

[![Release](https://img.shields.io/github/v/release/Immernachtreich/nidoran?color=e56b6f&labelColor=black&style=flat-square)](https://github.com/Immernachtreich/nidoran/releases)
[![Platforms](https://img.shields.io/badge/platforms-Linux%20%7C%20Windows%20%7C%20Android-eaac8b?labelColor=black&style=flat-square)](#install)
[![Databases](https://img.shields.io/badge/databases-Postgres%20%7C%20MySQL%20%7C%20SQLite%20%7C%20Redis%20%7C%20MongoDB-b56576?labelColor=black&style=flat-square)](#databases)
[![Built with Dioxus](https://img.shields.io/badge/built%20with-Dioxus%200.7-6d597a?labelColor=black&style=flat-square)](https://dioxuslabs.com)
[![Rust](https://img.shields.io/badge/rust-sqlx%200.9-355070?logo=rust&labelColor=black&style=flat-square)](https://github.com/launchbadge/sqlx)

[Install](#install) · [Features](#features) · [Shortcuts](#shortcuts) · [Your data](#your-data) · [Build from source](#build-from-source) · [Changelog](CHANGELOG.md)

</div>

<!-- </CENTERED SECTION FOR GITHUB DISPLAY> -->

## Install

Download the build for your platform from the [latest release](https://github.com/Immernachtreich/nidoran/releases/latest):

| Platform | Package |
| --- | --- |
| **Linux** | `.AppImage` (self-updating) or `.deb` |
| **Windows** | `.exe` installer or `.msi` |
| **Android** | `.apk` (arm64) |

```bash
chmod +x nidoran_*.AppImage && ./nidoran_*.AppImage
```

Nidoran checks GitHub for new releases and updates itself in place. The AppImage swaps itself out, Windows reinstalls silently, and Android downloads the new APK. Every download is checked against the release's `SHA256SUMS` first, and an update waits while you have unsaved edits. The AppImage also carries update information for [AppImageUpdate](https://github.com/AppImageCommunity/AppImageUpdate).

On Linux, the AppImage needs FUSE (`libfuse2`) and WebKitGTK 4.1, which most desktop distributions already have. It runs natively on Wayland; set `NIDORAN_X11=1` to run it through XWayland instead.

## Why Nidoran

It is a database tool in the spirit of DbGate, written in Rust. It starts quickly, keeps scrolling smooth on big results, and works the same on a 4K monitor and a phone. You can do almost everything from the keyboard, and nothing touches your database until you've seen the SQL it will run.

## Databases

<table>
  <tr>
    <td width="156px"><b>PostgreSQL</b></td>
    <td>Every database on the server, schemas, views, routines, triggers, <code>EXPLAIN ANALYZE</code>, <code>pg_stat_statements</code></td>
  </tr>
  <tr>
    <td><b>MySQL / MariaDB</b></td>
    <td>Tables, views, routines, triggers, events, <code>performance_schema</code> insights</td>
  </tr>
  <tr>
    <td><b>SQLite</b></td>
    <td>Open any file; <code>dbstat</code> sizes and pragmas</td>
  </tr>
  <tr>
    <td><b>Redis</b></td>
    <td>Every key type, TTLs, a <code>:</code> namespace tree, and a redis-cli style console</td>
  </tr>
  <tr>
    <td><b>MongoDB</b></td>
    <td>Collections and views, mongosh-style filters, aggregation pipelines, indexes, <code>mongodb+srv://</code></td>
  </tr>
</table>

## Features

### Browse and edit

**Fast data grid.** Paged tables with per-column filters (`>10`, `!foo`, `NULL`…), sorting, hidden columns, grouping with aggregates, and a card view on phones. Select a range of cells to see count, sum, average, min and max, and copy them with Ctrl+C.

**Edit in place, safely.** Change cells, add and delete rows, then press **Ctrl+S** to preview the exact SQL and **Enter** to run it in a single transaction. Changed your mind? Undo the last save afterwards.

**Paste like a spreadsheet.** Ctrl+V pastes rows copied from the grid or from a spreadsheet, and with a range selected it fills every selected cell.

**Watch mode.** Turn on auto refresh (every 1–60 s) and the cells that changed since the last refresh flash, with a count of changed rows on the Refresh button.

**Follow the data.** Open a row in a form view, see full cell values (text, JSON, images or hex), and jump to every row that references it through foreign keys with **Referenced by…**. The **Details** panel follows the cursor row and shows its fields, the rows it references and the rows that reference it, with breadcrumbs as you click through.

**Profile a column.** NULLs, distinct values, top values, min/max/average and a histogram, computed on the server for the whole filtered table.

**Structure editor.** Add, reorder and change columns, defaults and nullability, then review the generated `ALTER` statements before they run. Keys, indexes and foreign keys are listed alongside.

### Query

**SQL editor.** Syntax highlighting, alias-aware autocomplete, snippets with `{{placeholders}}`, formatting, find and replace, and parameters. Run the statement under the cursor with Ctrl+Enter, or all of them with Ctrl+Shift+Enter. Every result set of a script comes back, each in its own tab.

**Preview before you write.** Preview an `UPDATE` or `DELETE` to see how many rows it matches and each row before and after. It runs inside a transaction that is always rolled back.

**Real sessions.** Each query tab keeps its own connection, so `SET`, temp tables and transactions persist, with a Commit/Rollback badge while one is open. Long queries can be cancelled on the server.

**Explain plans.** A visual plan tree with the costly nodes highlighted, plus index suggestions you can add to the editor in one click.

**History that remembers.** Every run is searchable by word, connection, date or failure. Star the queries you want to keep and diff any two.

**Charts.** Turn the numeric columns of any result into a bar or line chart.

**Notebooks.** Mix SQL cells and notes, run them cell by cell, chart any result and export the whole notebook as a self-contained HTML page.

**AI assistant (optional, off by default).** Ask for a query in plain words, or have a failed query or an explain plan explained. It uses your own Anthropic API key and sends only table and column names and types plus your question or SQL, never row data.

### Tools

**Schema compare.** Diff two databases and get an ordered migration script you can run step by step.

**Data compare.** Match rows of a table on two sides by primary key and sync the differences.

**Health dashboard.** Sizes, unused indexes, full scans, dead rows and slow queries.

**Server activity.** Live sessions, with cancel query and end session.

**Search the whole database.** Find a value in every column of every table.

**Import and export.** CSV, TSV, JSON, Excel and SQL files, with column mapping, into new or existing tables. Exports stream rows straight to the file, so big tables don't need to fit in memory.

**Dump and restore.** Schema and/or data as a `.sql` file.

**Scratch database.** Send a filtered table or any result to a local SQLite database to keep, join or reshape it without touching the server.

**Schema docs.** Export the whole schema as Markdown or a self-contained HTML page.

### Connections

**Connect anywhere.** SSH tunnels (password, key or agent, through a bastion host too), TLS with client certificates, and connection URLs. Happy Eyeballs connects fast on flaky mobile networks.

**Safety modes per connection.** *Off*, *Confirm* (writes ask first) or *Read-only* (writes are refused, and the server session is opened read-only).

**Projects and colours.** Group connections into projects and colour-code production. Import your connections straight from a **DbGate** export, secrets included.

**Pick up where you left off.** Open tabs come back on restart, closed tabs reopen with Ctrl+Shift+T, the welcome page lists your recent tables, queries and connections, and a query log records everything the app ran for you.

**Split view.** Put two tabs side by side with `Ctrl+\`.

### Look and feel

**Themes with character.** *Phosphor* CRT terminals (amber, green, matte) with a boot screen, an *Instrument* panel theme in dark and paper, *Matte*, the original *Nidoran classic*, and more. Nidoran follows your system's light/dark setting with a theme for each, and you can override any colour and set the text size.

**Command palette.** Ctrl+Shift+P (or F1) reaches every command, tab and connection. Every shortcut is listed under Preferences → Shortcuts.

## Shortcuts

<details>
<summary><b>Show all shortcuts</b></summary>

**Everywhere**

| Keys | Action |
| --- | --- |
| `Ctrl+Shift+P` / `F1` | Command palette |
| `Ctrl+P` | Go to a table, view, routine, collection or key |
| `Ctrl+F` | Go to a column of the grid on screen |
| `Ctrl+T` | New query on the current database |
| `Ctrl+W` / `Ctrl+Shift+W` | Close the tab / close all tabs |
| `Ctrl+Shift+T` | Reopen the last closed tab |
| `Ctrl+S` | Save (preview the SQL, then `Enter` to run) |
| `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / redo grid changes |
| `Ctrl+\` | Split view: the tab and its neighbour side by side |
| `Ctrl+B` | Hide or show the sidebar |
| `Ctrl+Shift+/` | Show every shortcut |
| `Escape` | Close a dialog or menu |

**SQL editor**

| Keys | Action |
| --- | --- |
| `Ctrl+Enter` | Run the selection, or the statement at the cursor |
| `Ctrl+Shift+Enter` | Run every statement |
| `Ctrl+Space` | Autocomplete |
| `Tab` | Next `{{placeholder}}` of a snippet |
| `Ctrl+/` | Comment or uncomment lines |
| `Ctrl+Shift+F` | Format |
| `Ctrl+F` / `Ctrl+H` | Find / replace |
| `Ctrl+G` | Go to line |

**Data grid**

| Keys | Action |
| --- | --- |
| `Shift+Arrows` / `Shift+Click` | Select cells |
| `Ctrl+A` | Select all |
| `Shift+Space` / `Ctrl+Space` | Select whole rows / columns |
| `Ctrl+C` / `Ctrl+V` | Copy / paste cells (a selection is filled) |
| `F3` | View the full cell value |
| `F4` | Form view |
| `F5` / `Ctrl+R` | Refresh |
| `Ctrl+Shift+R` | Toggle auto refresh |
| `Ctrl+L` | Columns panel |
| `Insert` / `Ctrl+Delete` | Add a row / delete the selected rows |
| `Ctrl+Shift+C` | Clone the selected rows |
| `Ctrl+0` | Set NULL |
| `Ctrl+H` | Hide the column |
| `Ctrl+Shift+F` / `Ctrl+Shift+E` | Filter by the selected value / clear the filter |

</details>

## Your data

Connections, saved queries, history and preferences live in one file, written with owner-only permissions (mode 0600):

| Platform | Location |
| --- | --- |
| Linux | `~/.config/nidoran/connections.json` |
| Windows | `%APPDATA%\nidoran\connections.json` |
| Android | the app's private storage |

Nidoran talks only to your databases, to GitHub to check for updates, and, if you turn the AI assistant on, to the Anthropic API. There is no telemetry. Connection exports can leave passwords out, and the AI key is blanked when they do.

## Build from source

You need Rust and the [Dioxus CLI](https://dioxuslabs.com/learn/0.7/getting_started) (`dx`). On Linux you also need the WebKitGTK development packages.

```bash
git clone https://github.com/Immernachtreich/nidoran
cd nidoran/packages/desktop
dx serve --platform desktop      # or: dx bundle --platform desktop --release
```

```bash
cargo test -p ui                                        # unit + SQLite tests
cargo clippy -p ui -p desktop -p mobile --all-targets   # lints
```

Integration tests against real Postgres, MySQL, Redis and MongoDB servers are ignored by default; see [CLAUDE.md](CLAUDE.md#commands) for the Docker commands that start them. Debug builds keep their data in `nidoran-dev` instead of `nidoran`, so a development build never sees your real connections.

The workspace has three crates:

```
packages/
├─ ui/        # the whole app: components, database clients, styles
├─ desktop/   # Linux & Windows launcher (native Wayland)
└─ mobile/    # Android launcher
```

### Releasing

```bash
scripts/bump-version.sh 1.0.1 --commit   # version in every crate and Cargo.lock
git push origin main:production          # CI builds every platform, tags v1.0.1 and publishes
```

Add a section for the version to [CHANGELOG.md](CHANGELOG.md) first: the release workflow puts it at the top of the release notes.

<div align="center">

**Built with 🦀 Rust, [Dioxus](https://dioxuslabs.com), [sqlx](https://github.com/launchbadge/sqlx), [redis-rs](https://github.com/redis-rs/redis-rs) and the [MongoDB Rust driver](https://github.com/mongodb/mongo-rust-driver).**

</div>
