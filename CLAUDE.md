# Nidoran

A database viewer in the spirit of DbGate, for Linux desktop and Android. It supports
Postgres, MySQL and SQLite, plus Redis and MongoDB. It is built on Dioxus 0.7.1 and sqlx 0.9.

@AGENTS.md (Dioxus 0.7 API notes: `cx`, `Scope` and `use_state` are gone.)

## Layout

| Path | What |
|------|------|
| `packages/ui` | All app code and assets. `ui::App` is the root component. |
| `packages/desktop` | Launcher: undecorated window, no menu bar. Enables `ui/desktop`. Runs on Wayland natively (`native_wayland`; dioxus would force XWayland, which makes wheel scrolling jump and ignores the cursor theme), with WebKit's DMA-BUF renderer turned off only when no connected display is on a non-NVIDIA GPU (`nvidia_drives_displays`; off, WebKit paints on the CPU through shared memory and the whole app lags; a preset `WEBKIT_DISABLE_DMABUF_RENDERER` wins). With it on, WebKit drops its frames while the window is hidden, so the webview's background is set to the theme's `bg` (`ui::startup_background` in the launcher, then an effect in `App` on theme changes) instead of flashing white on switching back. `NIDORAN_X11=1` forces XWayland. |
| `packages/mobile` | Android launcher: `dioxus::launch(ui::App)`. |

There is no `web` package; it was removed from the workspace.

### `packages/ui/src`
- **`app.rs`** holds the following.
  - `AppState`: all shared state, as `Copy` signals provided via context.
  - `Tab`: if `query` is `Some`, it is a SQL tab; if `tool` is `Some` (`store::Tool`: Activity, Search, DataCompare; opened with `open_tool`, one Activity tab per connection) it is a tool tab; otherwise it is a table tab.
  - `AppState.cards`: grids show rows as cards (on by default on phones, `CardsToggle` in grid corners; swipe right opens the form, left an action sheet).
  - The global shortcuts JS: Ctrl+P (`finder::TableFinder`, `AppState.table_finder`), Ctrl+F (`finder::ColumnFinderDialog`: the script reads the visible `ColumnsPanel`'s `data-panel`/`data-columns` and sends `find-column:{json}`; the pick comes back through `AppState.column_request`); the same key again closes a picker, Ctrl+B (hide/show the sidebar, `AppState.sidebar_hidden`; the `ColumnsToggle` button in grid corners toggles the columns panel instead), Ctrl+W, Ctrl+Shift+W (`close_all_tabs`; tabs with unsaved edits stay and the first asks), Ctrl+T (`new_query` on `current_db`: the active tab's database, else the sidebar's; Redis console / MongoDB query for those engines), Ctrl+S, Ctrl+Shift+T (reopen the last closed tab), Ctrl+Tab / Ctrl+Shift+Tab (`cycle_tab`), Ctrl+Shift+/ (`show_shortcuts`). Down/Up in the objects pane's search box move into and through the listed items.
  - Closed tabs: `discard_tab` records each closed tab (not JSON tabs) in `Data.closed_tabs` (`store::ClosedTab`, newest first, 30 max, persisted); query tabs keep their live SQL via `AppState.query_texts`, which `QueryView` updates. `reopen_closed(i)` connects first if needed. Reopened from Ctrl+Shift+T, the tab bar's History menu (`TabBar`) and the command palette.
  - Open tabs restore on startup (`Prefs.restore_tabs`, on by default): `App` snapshots them every 2 s into `Data.open_tabs`/`active_open` (same `ClosedTab` shape; `save_open_snapshot` writes silently and saves on a blocking thread, ordered by `store::save_order` so an older snapshot never overwrites a newer save) and `restore_open_tabs` connects what they need and reopens them.
  - Query history: `AppState.history_open` shows `history::HistoryDialog` (also from a query tab, scoped to its connection); `open_query_on(conn, db, sql)` connects first if needed.
  - The connection form. File fields (`PathField`: SSH key, TLS files) have Browse: rfd on desktop; on Android a file input (`MobileBrowse`, reusing `importwizard::READ_PICKED`) whose file is copied, mode 0600, to `files/` in the app's storage, since scoped storage blocks typed paths.
  - Shared widgets: `Collapse`, `SearchBox` and `Field`.
  - Split view: `AppState.split` (left, right tab ids). Every tab view sits in a `.tab-pane` wrapper inside `.tab-panes`; views get `visible: pane_shown(id)` (active or in the split). An effect in `App` keeps it in step: picking a tab in the tab bar replaces the pane that was active, and closing either tab ends the split. `toggle_split` (Ctrl+\\, the tab bar's columns button, the palette) pairs the active tab with its neighbour.
  - Tabs carry their connection's colour (`.tab.has-color`, `--conn`). There is no banner for Confirm/ReadOnly connections (removed on request); the table title shows only the table name.
  - `COLORS`, the label swatches.
- **`sidebar.rs`** holds the following.
  - The connections pane.
  - Projects: group, rename, colour, and drag (mouse-event based).
  - `ConnItem`: click to connect.
  - The pane split.
- **`browser.rs`**: `DatabaseList` (the tree under a connection) and `ObjectsPanel` (tables, views, routines, triggers, events, and the pinned group). The database name and search box sit in `.pane-top`, outside the scrolling `.pane-body` (same in the Redis/MongoDB panels); saved queries come last (`.saved-bottom`).
- **`table.rs`** holds the following.
  - `TabBar`.
  - `TableView`: paged grid, per-column filters (applied on Enter), sort menu, hidden columns. Refresh is a split button whose dropdown sets auto refresh (`auto_every`, 1–60 s; Ctrl+Shift+R toggles). A one-second ticker refreshes only while the tab is active and nothing is being edited, loaded or saved, and the form view is closed.
  - Watch mode: after a refresh of the same view (filters and sort unchanged), the changed cells (`diff_rows`, rows matched by primary key) flash (`td.cell-changed`, cleared after 2.5 s) and the Refresh button counts the changed rows.
  - Grouping (column menu: Group by / aggregates): the tab's top pane lists the groups (`Pool::aggregate` in a `ResultGrid` with `on_row`), and the row grid moves to the bottom pane, showing the selected group's rows (its key values become `=`/`IS NULL` filters added in `load`). The first group is selected automatically; click or arrow keys pick another (`data-track-row` in `GRID_NAV`).
  - `ColumnsPanel`.
  - The grid JS (`GRID_NAV`), shared by `ResultGrid`: arrow keys, cell-range selection (Shift+click/drag/Shift+arrows, row numbers and column headers select rows/columns, Ctrl+A, Shift/Ctrl+Space; `td[data-sel]`, whole rows also `tr[data-selected]`) with a count/sum/avg/min/max box (`.sel-stats`; sums columns whose header has `data-num="true"`), Ctrl+C of the selected cells, the right-click menu and the grid shortcuts (F5/Ctrl+R, Ctrl+Shift+R auto refresh, F4 form view, Ctrl+L, Ctrl+Delete, Insert, Ctrl+Shift+C, Ctrl+0, Ctrl+H, Ctrl+Shift+F/E). Actions go to Rust through `window.__nidoranGrids[data-grid]` (`grid_channel`, `GridAction`) as row indices (`data-row`), new row ids (`data-new`) and the column (`data-ci`). Ctrl+V in a cell pastes tab-separated lines (`rowedit::parse_tsv` + `plan_paste`, sent as grid action `paste` through a hidden textarea): from the cell's column, or from the first column for a whole copied row (primary keys then left to DEFAULT, like cloning); the picked row first, then the rows below, then new rows. With several cells selected (the focused one among them), the paste fills the selection instead, repeated like a spreadsheet (`rowedit::plan_fill`: one value in every cell, a line in every row; a block that doesn't divide the selection pastes the normal way). Copy remembers which fields were cut short (`data-cut` cells, sent as `cut` marks), so a paste skips those instead of writing truncated values. Also the copy-trim JS. `use_grid_cleanup` unregisters a grid's channel on unmount. The grids' tbody carries `data-gen` (`grid_generation`: a hash of the rows and columns shown); when it changes, GRID_NAV drops the cell selection, since the selection is painted on reused row elements. The cards script relabels only the card grids a DOM change touched.
- **`preview.rs`**: "Preview" for one UPDATE/DELETE (query toolbar button, and "Preview changes" in the run confirm). `target` refuses what it can't read back (joins, USING, UPDATE … FROM, ORDER/LIMIT, WITH, several tables). `preview` runs on a new `QuerySession`: BEGIN, count, the matched rows before (200 max), the statement, the rows after (re-selected by primary key), then ROLLBACK and the connection is dropped. MyISAM tables are refused. `PreviewDialog`'s "Run it for real" runs the statement through the normal path.
- **`profile.rs`**: "Profile column" in the column menu: NULLs, distinct count, top values, min/max/avg and a histogram. Table tabs ask the server (`Pool::aggregate` with the tab's filters, plus a totals query when there are too many distinct values); result grids use the rows they hold (`for_rows`).
- **`details.rs`**: `RowDetails`, the table tab's "Details" side panel. While open, the grid has `data-track-row`, so GRID_NAV reports the cursor row (grid action `row`). Shows the row's fields, "References" (its foreign keys, followed with `Pool::page`) and "Referenced by" (`refs::find`, entries expand to list up to 20 rows). Clicking a related row shows it in the panel with breadcrumbs; a new grid row clears the trail.
- **`recent.rs`**: `Data.recent` (`store::Recent`, 40 max), recorded by `open_tab`/`open_object` (not for notebooks; restoring tabs keeps the old order). Ctrl+P lists pinned objects, then recent ones, then the rest. `RecentWork` on the welcome page lists recent tables, successful queries (`Data.history`) and connections by last use; `open_recent`/`open_connection` connect first.
- **`scratch.rs`**: the scratch database, a local SQLite `scratch.db` in the config dir, saved as the connection "Scratch (local)" (found by engine + path, created by `scratch_conn`). "To scratch" (table toolbar: every row matching the filters via `export_rows`, 200k max; result grids: the rows shown) creates a table with INTEGER/REAL/TEXT columns guessed from the values (`ImportPlan` + `import_rows`). CSV gets there through the import wizard.
- **`notebook.rs`**: query notebooks (`Data.notebooks`, `store::Notebook`/`Cell` with ids stable across moves), opened as `Tool::Notebook` tabs (`table.name` = notebook id; the view keeps the tab title in step). Edits stay in a draft and are written after a second of quiet and on unmount. Cells run through `Pool::run` (60 s timeout, query log source "Notebook"); `refused` blocks `sql::risky` statements, and any write on Confirm/ReadOnly connections. "Export HTML" writes a self-contained page (results up to 500 rows, an SVG bar chart for cells with the chart toggle). Created and opened from the palette.
- **`ai.rs`**: the opt-in AI assistant (Prefs General: `Prefs.ai`, `Prefs.ai_key`, else `ANTHROPIC_API_KEY`; the key is blanked in exports without passwords). It sends the engine, table/column names and types (`schema_text`, never rows), and the question or SQL+error / SQL+plan (`plan_text`) to the Anthropic Messages API: raw HTTPS through ureq (no Rust SDK), model `claude-opus-5-5`, effort medium, structured output `{sql, explanation}`, `fallbacks: "default"` (beta `server-side-fallback-2026-07-01`). A `refusal` stop reason is shown as an error. `AiDialog` comes from the query toolbar: Ask, Explain error (after a failed run), Explain plan (while a plan is shown).
- **`query.rs`**: `QueryView`. The SQL editor is a transparent `<textarea>` over a highlighted `<pre>`, with a marks `<pre>` underneath (find matches, bracket pair, current statement, error line) and a line-number gutter. A JS bridge sends `{t: state|key|run|runall|format|complete|find|replace|goto}`; Ctrl+/ toggles comments in JS. Running: selection, else statement at caret (Ctrl+Enter), or all (Ctrl+Shift+Enter) → params dialog → risky-statement confirm → connection safety (`Safety` Off/Confirm/ReadOnly on `ConnConfig`: Confirm lists writes in the confirm, ReadOnly refuses them and the connection is opened read-only on the server) → `run_limited` (timeout, server-side cancel via `Pool::cancel`). Each query tab keeps one connection (`db::QuerySession`, `Pool::run_session`), so `SET`, temp tables and transactions persist; an open transaction shows a Commit/Rollback badge. Every result set comes back (`QueryOutput.sets`, tabs above the grid), each up to 1000 rows; Fetch more reruns read-only SQL with 10× the limit (100k max). Explain (split button, Analyze on Postgres) shows `plan::PlanView`. Snippets (`Data.snippets` + `store::BUILTIN_SNIPPETS`, edited in `snippets::SnippetsDialog`) are offered by autocomplete; Tab jumps between `{{placeholders}}`. Explain also suggests indexes (`plan::suggest`, dropped if `Pool::structure` already has an index starting with that column); "Add to editor" appends the SQL. Runs go to `Data.history`; Ctrl+S saves to `Data.queries`.
- **`results.rs`**: `ResultGrid`, the query result grid. Sort/filter/hide happen in memory on the fetched rows; it reuses `ColumnsPanel`, `ColumnMenu` and the filter syntax from `table.rs`.
- **`prefs.rs`**: `Prefs` (in `Data.prefs`): theme preset, per-token colour overrides and text size, plus `PrefsDialog` (sidebar gear), in tabs (`PrefsTab` in `AppState.prefs_tab`): Theme (presets grouped by skin as Terminal / Instrument / Classic, colour overrides), General (text size, startup) and Shortcuts (`prefs::KEYS`; keep it in step when adding a shortcut). `Prefs::css()` emits a `<style>` whose `:root` overrides app.css tokens; text size is webview zoom on desktop, CSS `zoom` elsewhere. Keep colours in app.css as tokens (`color-mix(in srgb, var(--x) N%, transparent)` for tints) so presets, including the light one, apply.
- **Skins**: each preset has a `skin` (`prefs::Skin`): Plain (app.css only), Instrument ("Instrument" and the light "Instrument paper": `assets/styling/instrument.css`, plus `instrument-light.css` for light presets (`Prefs::light`), inlined like phosphor.css; numbered sidebar panels via a CSS counter, keys, LEDs, dot-grid and ruler-tick image tiles, a maker's plate on the welcome page) or Phosphor. Non-plain skins get the status-line title bar. `Preset.mono_logo` picks `assets/logo-mono.svg` (matte themes and Instrument). The paint-budget rules below apply to every skin.
- **Phosphor themes** (`Skin::Phosphor`: "Phosphor amber" (the default), "Phosphor green" and "Matte terminal"; "Matte" and "Nidoran classic" are normal themes): `App` adds `assets/styling/phosphor.css` (inlined with `include_str!`, so switching themes removes it), the `BootScreen` start-up lines (removed after 2.8 s; played once per theme picked, tracked in `Prefs.booted`), scanlines on the static chrome, a status-line title bar and the ASCII `assets/banner.txt` on the welcome page. Fonts: JetBrains Mono (UI) and VT323 (headings), both bundled. phosphor.css uses only the colour tokens, so overrides still apply. WebKitGTK drops `font:` shorthands that use `var()`; set `font-family`/`font-size` separately. Keep it cheap to paint (WebKitGTK paints on the CPU here): no endless animations over large areas, no blur on often-repainted text, no full-window overlay, no custom `::-webkit-scrollbar` (turns off the accelerated overlay scrollbars) and no dotted grid borders; each of those measurably cut grid scrolling fps.
- **`configimport.rs`**: `ImportConfigDialog` (sidebar upload button): adds connections and projects from a Nidoran export (`store::parse`) or a DbGate export zip (`connections.jsonl`; `crypt:` secrets decrypted with the key in `config.jsonl`, itself under DbGate's built-in key; `simple-encryptor` format). Same-named projects merge; already-saved connections are skipped.
- **`schemacompare.rs`**: schema compare tab (`CompareView`, opened from the objects pane; `Tab.compare`). Picks a source and a target (connection + database, same engine), lists the objects of both (tables, views, routines, triggers, events; per-kind tick toggles; plans are keyed by `object_key(kind, name)`), then plans per table: `plan_create` (MySQL `SHOW CREATE TABLE` / SQLite `sqlite_master` via `Pool::create_ddl`; built from `Structure` for Postgres), `plan_alter` (columns matched by name and passed to `structure::alter_sql`; indexes and foreign keys by name; primary key differences only noted), `plan_drop`. Other objects: `Pool::object_def` (the `definition`; Postgres routines one statement per overload with their signatures), `plan_object` compares them normalized (MySQL `DEFINER` and the source database qualifier stripped, whitespace ignored): changed ones are dropped and created again, Postgres routines replaced per overload with CREATE OR REPLACE. `script` orders statements by `Phase` (drop triggers/views/routines, drop FKs, drop indexes, create, alter, add indexes, add FKs, create routines/views/triggers+events, drop tables; new tables after the new tables they reference, views after the views they use via `link_views`; object drops in reverse). Runs one statement at a time on the target, stopping at the first error; drops are unticked by default.
- **`plan.rs`**: EXPLAIN SQL per engine (`explain_sql`), parsing Postgres/MySQL JSON and SQLite `EXPLAIN QUERY PLAN` into `Plan`, and `PlanView` (tree, costly nodes highlighted).
- **`history.rs`**: `HistoryDialog`: search (every word), connection/period/starred/failed filters, stars (`HistoryEntry.starred`; starred entries survive the 200 limit), and a two-entry line diff (`line_diff`, LCS).
- **`refs.rs`**: `ReferencedBy` ("Referenced by…" in the grid menu and swipe sheet, grid action `refs`): `Pool::referencing` (structure.rs) lists foreign keys pointing at the table; each is counted for the row and opens the table filtered.
- **`querylog.rs`**: every query run, in `query-log.jsonl` (30 days, 5,000 entries; `tidy` cuts long SQL and hides Redis secrets such as AUTH).
- **`json.rs`**: JSON viewer/editor modal (`JsonDoc`); a failed save sets `JsonDoc.error`, which reopens it in edit mode. Edit mode is `JsonEditor`: a transparent textarea over highlighted text with line numbers, like the SQL editor; the browser owns the text, and `JSON_EDITOR_JS` does the editing keys (Tab/Shift+Tab indent by two, auto-indent on Enter, auto-closed brackets and quotes, Ctrl+D, Ctrl+Shift+K, Alt+Up/Down, smart Home, Ctrl+Shift+F format, Ctrl+Enter apply) through `execCommand('insertText')`, so native undo/redo covers every edit, Format included.
- **`update.rs`**: self-update; in-place installs are checked against the release's `SHA256SUMS` (written by the release workflow) and refused while tabs have unsaved edits.
- **`savelog.rs`**: undo for saved grid edits. Before saving, `TableView` keeps old values (`reverts`) and whole deleted rows (`deleted_rows`); `Pool::save_rows(table, changes, pk)` returns inserted keys (RETURNING on Postgres/SQLite, last insert id on MySQL for a one-column key). `undo_statements` builds the reverse (re-insert, delete inserted, revert updates) and `Pool::apply_sql` runs it in a transaction. `SavesMenu` next to Save; only the newest not-undone save can be undone.
- **`health.rs`**: `HealthView` tool tab (`Tool::Health`, one per connection + database): `Pool::health` runs the per-engine `queries` (sizes, unused indexes, full scans, dead rows, slow queries via pg_stat_statements / performance_schema; SQLite via pragmas and dbstat). A section that fails shows its error.
- **`schemadoc.rs`**: `SchemaDocDialog` (objects menu, "Export schema docs…"): `collect` then `markdown`/`html` (self-contained page) with columns, keys, indexes, references and other objects.
- **`activity.rs`**: `ActivityView` tool tab: `Pool::activity` sessions (refreshed every 3 s while active), cancel query / end session via `Pool::kill`. Not for SQLite.
- **`dbsearch.rs`**: `SearchView` tool tab: `Pool::search` counts matches per column in every table (text: case-insensitive contains; numbers: equality); a hit opens the table filtered (`AppState::open_filtered`).
- **`datacompare.rs`**: `DataCompareView` tool tab: rows of one table on two sides matched by primary key (`diff`), sync script (`sync_sql`) applied in one transaction.
- **`cellview.rs`**: `CellViewer` (F3 / "View full value"): fetches a whole cell by primary key (`fetch`), shows text/JSON, images, or a hex dump; copy or save.
- **`chart.rs`**: `ResultChart`, SVG bar/line chart of a result grid's numeric columns (toggle in `ResultGrid`). Series colours are the `--series-N` tokens.
- **`dump.rs`**: `DumpDialog` (objects menu): dump tables (schema and/or data as INSERTs, FKs last) to a .sql file, or restore one in a transaction.
- **`dropdown.rs`**: `Select` (with `Opt`), the themed dropdown used everywhere instead of `<select>` (GTK draws a native select's list in its own colours). The open list is drawn by `DropdownLayer` at `App`'s root (dialogs are centred with a transform, which would misplace and clip a fixed list inside them), below the button or above it when there's no room; keys: arrows, PgUp/PgDn, Home/End, Enter, Esc/Tab, letters jump; more than 10 options get a search box. Themes style it via `.dropdown`, `.dropdown-menu` and `.dropdown-option.active`.
- **`finder.rs`**: the Ctrl+P / Ctrl+F pickers, built on `Picker` (palette look; type to filter by every word, ↑/↓/PgUp/PgDn, Enter, Esc). Ctrl+P lists the objects of `current_db`: SQL objects (tables/views open a tab, routines their definition), MongoDB collections, or Redis keys found with `SCAN MATCH *text*` as you type.
- **`palette.rs`**: `CommandPalette` (Ctrl+Shift+P / F1, the ⌘ button on phones): app commands plus open tabs and saved connections, filtered by every typed word. Commands that can't run show why (`Command::unless`). The sidebar's export/import/log/preferences dialogs are opened through `AppState` flags (`export_open`, …) and rendered by `App`, so the palette can open them while the sidebar is hidden.
- **`saved.rs`**: `SavedQueries`, the saved queries of the selected database in the objects pane (open, rename with F2/double-click, delete with a second click).
- **Redis and MongoDB** are not `db::Pool` engines.
  - `app::Session.backend` is `Backend::{Sql(Pool), Redis(Box<Redis>), Mongo(Mongo)}`. `Session::sql()` returns the pool only for SQL, so SQL-only features see a NoSQL session as "no pool". `Engine::is_sql()` tells them apart; SQL-only `match`es fold Redis/Mongo into the SQLite arm with a "never get here" comment.
  - Their tabs are tool tabs (`store::Tool::{RedisKey, RedisConsole, MongoCollection, MongoQuery}`). The object ones (`Tool::is_object`) keep the key/collection in `Tab.table.name` and open via `AppState::open_object`, so restore and reopen work unchanged.
  - `browser.rs` `ObjectsPanel` hands Redis to `RedisKeysPanel` and MongoDB to `MongoCollectionsPanel`. Redis databases are numbers (`db0`…, empty ones dimmed).
  - **`rediskv.rs`** (named so it doesn't shadow the `redis` crate): `connect` (SSH tunnel, TLS, Happy Eyeballs), a `ConnectionManager` per db index, `scan` (TYPE+PTTL pipelined on the raw name bytes; names that aren't UTF-8 come back as `KeyInfo.binary`, listed but not openable), typed `page` reads (`Page.partial` for values not shown whole), writes (field/member renames in MULTI/EXEC; list slots changed by a Lua EVAL that first checks the slot still holds the loaded value), and `cmd` for the console. `is_write` refuses writes on ReadOnly connections; `refused` blocks SELECT/SUBSCRIBE/MONITOR… in the console. `render` prints replies like redis-cli.
  - **`redisview.rs`**: `RedisKeysPanel` (SCAN pattern on Enter, `:` namespace tree via `rediskv::level`), `RedisKeyView` (string editor with Ctrl+S; other types in a `ResultGrid` with an entry editor; TTL, rename, delete) and `RedisConsole` (↑/↓ history).
  - **`mongo.rs`**: `connect` (`mongodb+srv` can't go through SSH; tunnels use `directConnection`), plus find/count/aggregate/command/insert/replace/delete/indexes. `relaxed` parses mongosh-style input (unquoted keys, single quotes, `ObjectId()`, `ISODate()`, regex…) into BSON. Read-only connections allow only `read_command`s and no `$out`/`$merge`.
  - **`mongoview.rs`**: `MongoCollectionsPanel`, `MongoCollectionView` (filter/sort/projection on Enter, paging, documents re-fetched by `_id` and edited in the JSON modal, number types kept by `mongo::keep_types`, indexes) and `MongoQueryView` (Find/Aggregate/Command).
  - **`nosql.rs`**: what both share: `needs_confirm`/`read_only` (connection safety), `log` (query log) and `ConfirmDialog`. Deletes always confirm; on Confirm connections so does creating a key or collection.
- **`sql.rs`**: tokenizer for highlighting, autocomplete (`complete()`, alias-aware), `format()` (via the `sqlformat` crate), and UTF-16↔byte offset helpers.
- **`db.rs`** holds the following.
  - `ConnConfig`, `Pool` and `connect`.
  - Schema browsing: `databases`, `objects` and `columns`.
  - `page()`: a table page with filters and sort.
  - `run()`: raw SQL.
  - Filter parsing (`parse_filter`, `where_clause`).
- **`ssh.rs`**: SSH tunnels (`open`): a local port forwarded over russh, optionally through a bastion. Keepalives every 15 s; if the SSH session drops, the next connection through the tunnel opens a new one. Query-tab connections idle for 30 s or more are pinged before use (`SESSION_CHECK_AFTER`) and replaced if dead.
- **`net.rs`**: `fastest_addr` (Happy Eyeballs). `db::connect` and the SSH tunnel resolve the host themselves and race its addresses, because tokio tries them one by one and an IPv6 address that goes nowhere (common on mobile data) would eat the whole connect timeout. Postgres pins the winner with `hostaddr` (TLS still uses the name); MySQL connects by IP unless it verifies the server name.
- **`store.rs`** holds the following.
  - Persisted `Data`: projects, connections, pins, saved queries, run history (newest first, 200 max) and closed tabs.
  - Storage path: `~/.config/nidoran/connections.json`, `%APPDATA%\nidoran\connections.json` on Windows, or app files on Android. Debug builds (`dx serve`, `dx build`, `cargo run`, tests) use `nidoran-dev` instead (`store::DIR_NAME`), so a development build never sees the installed app's connections, which are real production databases.
  - Writes are atomic with mode 0600. A corrupt file is moved to `.json.bak`.
- **`assets/styling/app.css`**: all styles. Theme tokens are on `:root`, using the coolors palette 355070-6d597a-b56576-e56b6f-eaac8b. Inter is bundled in `assets/fonts`.

## Commands

```sh
cargo clippy -p ui -p desktop -p mobile --all-targets   # keep clean
cargo test -p ui                                        # unit + SQLite tests
dx fmt                                                  # rsx formatting
cd packages/desktop && dx build --platform desktop      # or: dx serve --platform desktop
scripts/bump-version.sh 0.9.0 [--commit]                # version in all crates + Cargo.lock
```

Integration tests against real servers are ignored by default. Start the containers, load the fixtures, then run:

```sh
docker run -d --rm --name nidoran-pg -e POSTGRES_PASSWORD=pw -p 127.0.0.1:55432:5432 postgres:17-alpine
docker run -d --rm --name nidoran-my -e MYSQL_ROOT_PASSWORD=pw -e MYSQL_DATABASE=shop -p 127.0.0.1:53306:3306 mysql:8.0
NIDORAN_TEST_PG='postgres://postgres:pw@127.0.0.1:55432/postgres' \
NIDORAN_TEST_MYSQL='mysql://root:pw@127.0.0.1:53306/shop' \
cargo test -p ui real_servers -- --ignored --test-threads=1   # parallel runs see each other's tables
```

Redis and MongoDB have their own ignored tests. The Redis one runs `FLUSHDB` on db 9; the MongoDB one uses the `nidoran_test` database.

```sh
docker run -d --rm --name nidoran-redis -p 127.0.0.1:56379:6379 redis:7-alpine
docker run -d --rm --name nidoran-mongo -p 127.0.0.1:57017:27017 mongo:8
NIDORAN_TEST_REDIS=redis://127.0.0.1:56379 NIDORAN_TEST_MONGO=mongodb://127.0.0.1:57017 \
cargo test -p ui works_on_a_real_server -- --ignored
```

The expected fixtures (tables, views, routines, triggers, events) are listed in comments in `browses_real_servers` in `db.rs`.

## Conventions and gotchas

- **Closures used as event handlers must stay `Copy`.**
  - Rebind any signal the closure writes inside it: `let mut x = x;`.
  - Keep non-Copy data in a `use_signal`.
  - Never hold `.peek()`/`.read()` across `.await`; clippy flags it.
- **`dx fmt` can drop the `;` after a struct literal in a `{ let …; rsx! {} }` block inside an rsx loop.** Check that it still compiles after formatting.
- **rsx `key`s must be format strings, and only on the first node of a loop body.**
- **Repeated `class:` attributes merge only if each is a format string or an `if` expression.**
- **Values reach the UI as text.**
  - Table pages cast to text in SQL, cutting cells at 500 chars and binary at a 32-byte hex preview.
  - Raw queries use the text protocol (`sqlx::raw_sql`) and decode per engine. SQLite: check `is_null()` before `type_info()`.
- **Postgres needs a separate connection per database.** `Pool::Postgres(Pg)` wraps the main pool plus small lazy per-database pools (`Pg::conn(db)`, max 3, idle 60 s) used for browsing and paging; it derefs to `PgPool`, so executor calls take `&**p`. Unsorted Postgres pages order by the primary key.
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
- **Dropdowns are `dropdown::Select`, never `<select>`.**
- **Webview JS goes through `document::eval`.** Messages come back via `dioxus.send`. HTML5 drag and drop doesn't work in wry, so use mouse events.
- **New persisted fields need `#[serde(default)]`** so that older `connections.json` files still load.
- **Every saved-data change goes through `AppState::update`**, which writes to disk. Connection ids come from `Data::next_id` (`last_id`, never reused). If the file exists but can't be read, saves are refused (`store::load_error`) rather than overwriting it; backups are timestamped.
- **Tasks that must outlive the component that starts them** (connecting, reopening tabs) use `dioxus::dioxus_core::spawn_forever`.
- **SQL safety checks** (`sql::risky`/`writes`/`read_only`) tokenize in both dialects (`tokenize_as`, MySQL `#`/backslash vs standard) and union the statements, so neither lexing can hide a write.

## Known issues / not done

- Raw queries:
  - Postgres transaction state is detected with `now() <> statement_timestamp()` (simple protocol); MySQL/SQLite infer it from the statements run.
  - Cancel and timeouts stop the query on the server for Postgres (`pg_cancel_backend`) and MySQL (`KILL QUERY`). SQLite can't be interrupted: the UI stops waiting but the query finishes in the background.
  - Parameters are substituted as literals client-side (numbers and NULL bare, everything else quoted), not bound.
- Pins are keyed by the table's display name, so renaming a table drops its pin.
- The Android build is untested recently.

## Working agreements

- Never connect to, query or test against a database whose connection, host or database name contains "prod" or "production", nor any connection saved in the installed app's config. Database tests use only the containers above.

- Commit only when asked. The work so far is uncommitted on `main`.
- After changes, run clippy, the tests and the desktop build.
