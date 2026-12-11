> [!NOTE]
> **Nidoran 0.7: now with Redis and MongoDB.** Browse keys and collections, edit values and documents, and run commands next to your SQL databases, with the same SSH tunnels, TLS and safety modes.
>
> Grab the latest build from [**Releases**](https://github.com/Immernachtreich/nidoran/releases/latest). It keeps itself up to date.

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

[Install](#install) · [Features](#features) · [Shortcuts](#shortcuts) · [Build from source](#build-from-source)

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

Nidoran checks GitHub for new releases and updates itself in place. The AppImage swaps itself out, Windows reinstalls silently, and Android downloads the new APK.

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

**Follow the data.** Open a row in a form view, see full cell values (text, JSON, images or hex), and jump to every row that references it through foreign keys with **Referenced by…**.

**Structure editor.** Add, reorder and change columns, defaults and nullability, then review the generated `ALTER` statements before they run. Keys, indexes and foreign keys are listed alongside.

### Query

**SQL editor.** Syntax highlighting, alias-aware autocomplete, snippets with `{{placeholders}}`, formatting, find and replace, and parameters. Run the statement under the cursor with Ctrl+Enter, or all of them with Ctrl+Shift+Enter.

**Real sessions.** Each query tab keeps its own connection, so `SET`, temp tables and transactions persist, with a Commit/Rollback badge while one is open. Long queries can be cancelled on the server.

**Explain plans.** A visual plan tree with the costly nodes highlighted, plus index suggestions you can add to the editor in one click.

**History that remembers.** Every run is searchable by word, connection, date or failure. Star the queries you want to keep and diff any two.

**Charts.** Turn the numeric columns of any result into a bar or line chart.

### Tools

**Schema compare.** Diff two databases and get an ordered migration script you can run step by step.

**Data compare.** Match rows of a table on two sides by primary key and sync the differences.

**Health dashboard.** Sizes, unused indexes, full scans, dead rows and slow queries.

**Server activity.** Live sessions, with cancel query and end session.

**Search the whole database.** Find a value in every column of every table.

**Import and export.** CSV, TSV, JSON, Excel and SQL files, with column mapping, into new or existing tables. Exports stream rows straight to the file, so big tables don't need to fit in memory.

**Dump and restore.** Schema and/or data as a `.sql` file.

**Schema docs.** Export the whole schema as Markdown or a self-contained HTML page.

### Connections

**Connect anywhere.** SSH tunnels (password, key or agent, through a bastion host too), TLS with client certificates, and connection URLs. Happy Eyeballs connects fast on flaky mobile networks.

**Safety modes per connection.** *Off*, *Confirm* (writes ask first) or *Read-only* (writes are refused, and the server session is opened read-only).

**Projects and colours.** Group connections into projects and colour-code production. Import your connections straight from a **DbGate** export, secrets included.

**Pick up where you left off.** Open tabs come back on restart, closed tabs reopen with Ctrl+Shift+T, and a query log records everything the app ran for you.

### Look and feel

**Themes with character.** *Phosphor* CRT terminals (amber, green, matte) with a boot screen, an *Instrument* panel theme in dark and paper, *Matte*, the original *Nidoran classic*, and more. You can override any colour and set the text size.

**Command palette.** Ctrl+Shift+P (or F1) reaches every command, tab and connection. Every shortcut is listed under Preferences → Shortcuts.

## Shortcuts

<details>
<summary><b>Show all shortcuts</b></summary>

| Keys | Action |
| --- | --- |
| `Ctrl+Shift+P` / `F1` | Command palette |
| `Ctrl+P` | Go to a table, view, routine, collection or key (↑/↓ to pick, Enter to open) |
| `Ctrl+F` | Go to a column of the grid on screen |
| `Ctrl+B` | Hide/show the sidebar |
| `Ctrl+S` | Save (preview the SQL, then `Enter` to run) |
| `Ctrl+T` | New query on the current database |
| `Ctrl+W` | Close tab |
| `Ctrl+Shift+W` | Close all tabs |
| `Ctrl+Shift+T` | Reopen the last closed tab |
| `Ctrl+\` | Split view: the tab and its neighbour side by side |
| `Ctrl+Enter` | Run the statement under the cursor |
| `Ctrl+Shift+Enter` | Run everything |
| `Ctrl+/` | Toggle comment |
| `F5` / `Ctrl+R` | Refresh the grid |
| `Ctrl+Shift+R` | Toggle auto refresh |
| `F3` | View the full cell value |
| `F4` | Form view |
| `Ctrl+L` | Columns panel |
| `Insert` / `Ctrl+Delete` | Add / delete rows |
| `Ctrl+A`, `Shift+Click`, `Shift+Arrows` | Select cells |
| `Ctrl+V` | Paste copied rows or spreadsheet cells into the grid |
| `Ctrl+Shift+/` | Show every shortcut |

</details>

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

The workspace has three crates:

```
packages/
├─ ui/        # the whole app: components, database clients, styles
├─ desktop/   # Linux & Windows launcher (native Wayland)
└─ mobile/    # Android launcher
```

<div align="center">

**Built with 🦀 Rust, [Dioxus](https://dioxuslabs.com), [sqlx](https://github.com/launchbadge/sqlx), [redis-rs](https://github.com/redis-rs/redis-rs) and the [MongoDB Rust driver](https://github.com/mongodb/mongo-rust-driver).**

</div>
