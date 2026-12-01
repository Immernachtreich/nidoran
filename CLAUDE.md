# Nidoran

A database viewer in the spirit of DbGate, for Linux desktop and Android. It supports
Postgres, MySQL and SQLite. It is built on Dioxus 0.7.1 and sqlx 0.9.

@AGENTS.md (Dioxus 0.7 API notes: `cx`, `Scope` and `use_state` are gone.)

## Layout

| Path | What |
|------|------|
| `packages/ui` | All app code and assets. `ui::App` is the root component. |
| `packages/desktop` | Launcher: undecorated window, no menu bar. Enables `ui/desktop`. |
| `packages/mobile` | Android launcher: `dioxus::launch(ui::App)`. |

There is no `web` package; it was removed from the workspace.

### `packages/ui/src`
- **`app.rs`** holds the following.
  - `AppState`: all shared state, as `Copy` signals provided via context.
  - `Tab`: if `query` is `Some`, it is a SQL tab; otherwise it is a table tab.
  - The global shortcuts JS: Ctrl+P (table search), Ctrl+F (active tab's column search), Ctrl+W, Ctrl+S.
  - The connection form.
  - Shared widgets: `Collapse`, `SearchBox` and `Field`.
  - `COLORS`, the label swatches.
- **`sidebar.rs`** holds the following.
  - The connections pane.
  - Projects: group, rename, colour, and drag (mouse-event based).
  - `ConnItem`: click to connect.
  - The pane split.
- **`browser.rs`**: `DatabaseList` (the tree under a connection) and `ObjectsPanel` (tables, views, routines, triggers, events, and the pinned group).
- **`table.rs`** holds the following.
  - `TabBar`.
  - `TableView`: paged grid, per-column filters (applied on Enter), sort menu, hidden columns.
  - `ColumnsPanel`.
  - The grid JS (`GRID_NAV`): arrow keys, Shift row selection, Ctrl+C, the right-click menu and the grid shortcuts (F5/Ctrl+R, F4 form view, Ctrl+L, Ctrl+Delete, Insert, Ctrl+Shift+C, Ctrl+0, Ctrl+H, Ctrl+Shift+F/E). Actions go to Rust through `window.__nidoranGrids[data-grid]` (`grid_channel`, `GridAction`) as row indices (`data-row`), new row ids (`data-new`) and the column (`data-ci`). Also the copy-trim JS.
- **`query.rs`**: `QueryView`. The SQL editor is a transparent `<textarea>` over a highlighted `<pre>`, with a marks `<pre>` underneath (find matches, bracket pair, current statement, error line) and a line-number gutter. A JS bridge sends `{t: state|key|run|runall|format|complete|find|replace|goto}`; Ctrl+/ toggles comments in JS. Running: selection, else statement at caret (Ctrl+Enter), or all (Ctrl+Shift+Enter) → params dialog → risky-statement confirm → `run_limited` (timeout, server-side cancel via `Pool::cancel`). Runs go to `Data.history`; Ctrl+S saves to `Data.queries`.
- **`results.rs`**: `ResultGrid`, the query result grid. Sort/filter/hide happen in memory on the fetched rows; it reuses `ColumnsPanel`, `ColumnMenu` and the filter syntax from `table.rs`.
- **`prefs.rs`**: `Prefs` (in `Data.prefs`): theme preset, per-token colour overrides and text size, plus `PrefsDialog` (sidebar gear). `Prefs::css()` emits a `<style>` whose `:root` overrides app.css tokens; text size is webview zoom on desktop, CSS `zoom` elsewhere. Keep colours in app.css as tokens (`color-mix(in srgb, var(--x) N%, transparent)` for tints) so presets, including the light one, apply.
- **`configimport.rs`**: `ImportConfigDialog` (sidebar upload button): adds connections and projects from a Nidoran export (`store::parse`) or a DbGate export zip (`connections.jsonl`; `crypt:` secrets decrypted with the key in `config.jsonl`, itself under DbGate's built-in key; `simple-encryptor` format). Same-named projects merge; already-saved connections are skipped.
- **`schemacompare.rs`**: schema compare tab (`CompareView`, opened from the objects pane; `Tab.compare`). Picks a source and a target (connection + database, same engine), lists the tables of both, then plans per table: `plan_create` (MySQL `SHOW CREATE TABLE` / SQLite `sqlite_master` via `Pool::create_ddl`; built from `Structure` for Postgres), `plan_alter` (columns matched by name and passed to `structure::alter_sql`; indexes and foreign keys by name; primary key differences only noted), `plan_drop`. `script` orders statements by `Phase` (drop FKs, drop indexes, create, alter, add indexes, add FKs, drop tables; new tables after the new tables they reference). Runs one statement at a time on the target, stopping at the first error; drops are unticked by default.
- **`saved.rs`**: `SavedQueries`, the saved queries of the selected database in the objects pane (open, rename with F2/double-click, delete with a second click).
- **`sql.rs`**: tokenizer for highlighting, autocomplete (`complete()`, alias-aware), `format()` (via the `sqlformat` crate), and UTF-16↔byte offset helpers.
- **`db.rs`** holds the following.
  - `ConnConfig`, `Pool` and `connect`.
  - Schema browsing: `databases`, `objects` and `columns`.
  - `page()`: a table page with filters and sort.
  - `run()`: raw SQL.
  - Filter parsing (`parse_filter`, `where_clause`).
- **`store.rs`** holds the following.
  - Persisted `Data`: projects, connections, pins, saved queries and run history (newest first, 200 max).
  - Storage path: `~/.config/nidoran/connections.json`, `%APPDATA%\nidoran\connections.json` on Windows, or app files on Android.
  - Writes are atomic with mode 0600. A corrupt file is moved to `.json.bak`.
- **`assets/styling/app.css`**: all styles. Theme tokens are on `:root`, using the coolors palette 355070-6d597a-b56576-e56b6f-eaac8b. Inter is bundled in `assets/fonts`.

## Commands

```sh
cargo clippy -p ui -p desktop -p mobile --all-targets   # keep clean
cargo test -p ui                                        # unit + SQLite tests
dx fmt                                                  # rsx formatting
cd packages/desktop && dx build --platform desktop      # or: dx serve --platform desktop
```

Integration tests against real servers are ignored by default. Start the containers, load the fixtures, then run:

```sh
docker run -d --rm --name nidoran-pg -e POSTGRES_PASSWORD=pw -p 127.0.0.1:55432:5432 postgres:17-alpine
docker run -d --rm --name nidoran-my -e MYSQL_ROOT_PASSWORD=pw -e MYSQL_DATABASE=shop -p 127.0.0.1:53306:3306 mysql:8.0
NIDORAN_TEST_PG='postgres://postgres:pw@127.0.0.1:55432/postgres' \
NIDORAN_TEST_MYSQL='mysql://root:pw@127.0.0.1:53306/shop' \
cargo test -p ui browses_real_servers -- --ignored
```

The expected fixtures (tables, views, routines, triggers, events) are listed in comments in `browses_real_servers` in `db.rs`.

## Conventions and gotchas

- **Closures used as event handlers must stay `Copy`.**
  - Rebind any signal the closure writes inside it: `let mut x = x;`.
  - Keep non-Copy data in a `use_signal`.
  - Never hold `.peek()`/`.read()` across `.await`; clippy flags it.
- **rsx `key`s must be format strings, and only on the first node of a loop body.**
- **Repeated `class:` attributes merge only if each is a format string or an `if` expression.**
- **Values reach the UI as text.**
  - Table pages cast to text in SQL, cutting cells at 500 chars and binary at a 32-byte hex preview.
  - Raw queries use the text protocol (`sqlx::raw_sql`) and decode per engine. SQLite: check `is_null()` before `type_info()`.
- **Postgres needs a separate connection per database.** `connect_options().database(db)` is used for browsing, paging and running.
- **MySQL**: cast `information_schema` columns to `CHAR`. `run()` issues `USE db` first.
- **Dynamic SQL goes through `sqlx::AssertSqlSafe`.**
  - Identifiers are always quoted with `quote_ident` or `quote_mysql`.
  - Filter values are bound parameters.
- **Filters**:
  - Numeric columns use strict comparison. Non-numeric columns use LIKE, or ILIKE on Postgres.
  - A non-number value on a numeric column is an error.
  - Negative filters include NULL rows.
- **Tabs stay mounted (hidden) to keep their state.** Tab ids come from `max + 1`.
- **Unsaved edits**: a tab calls `state.set_dirty(id, bool)`; `close_tab` then asks (`CloseConfirm` in `app.rs`) and `discard_tab` closes without asking.
- **Ctrl+S** bumps `AppState.save_request`; each tab kind listens and acts only if it is the active tab.
- **Webview JS goes through `document::eval`.** Messages come back via `dioxus.send`. HTML5 drag and drop doesn't work in wry, so use mouse events.
- **New persisted fields need `#[serde(default)]`** so that older `connections.json` files still load.
- **Every saved-data change goes through `AppState::update`**, which writes to disk.

## Known issues / not done

- Dragging connections and projects in the sidebar does not work reliably. The user deferred it.
- Raw queries:
  - Postgres runs each one on a fresh connection, so `SET`, temp tables and transactions don't persist.
  - Results stop at 1000 rows; later statements in the script don't run.
  - Cancel and timeouts stop the query on the server for Postgres (`pg_cancel_backend`) and MySQL (`KILL QUERY`). SQLite can't be interrupted: the UI stops waiting but the query finishes in the background.
  - Statement splitting is token-based: `;` inside Postgres `$$` bodies or after MySQL `DELIMITER` splits wrongly.
  - Parameters are substituted as literals client-side (numbers and NULL bare, everything else quoted), not bound.
- Paging has no primary-key tiebreaker, so sorting on a non-unique column can repeat or skip rows across pages.
- Pins are keyed by the table's display name, so renaming a table drops its pin.
- The Android build is untested recently.

## Working agreements

- Commit only when asked. The work so far is uncommitted on `main`.
- After changes, run clippy, the tests and the desktop build.
