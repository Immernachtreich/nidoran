# Changelog

## 1.1.2

### New

- The JSON editor highlights the JSON while you edit and shows line numbers. Tab and Shift+Tab indent and outdent by two spaces (every selected line), Enter keeps the indent, brackets and quotes close themselves, Ctrl+D duplicates, Ctrl+Shift+K deletes and Alt+Up/Down moves lines, and Home goes to the first character. Undo and redo cover every edit, Format included.
- The split between the SQL editor and its results can be dragged; double-click the divider to reset it.

### Changed

- Every dropdown follows the theme, its list included, instead of the system's grey one. Arrow keys, Enter and Escape work in the list, letters jump to a choice, and long lists (tables, databases, collections, connections) have a search box.

## 1.1.1

### Fixed

- The whole app lagged on Wayland (typing in the query and JSON editors, browsing a table's structure): WebKit's GPU renderer was always turned off, so every frame was painted on the CPU. It is now off only when an NVIDIA GPU drives the displays; `WEBKIT_DISABLE_DMABUF_RENDERER=1` still turns it off.
- Typing in a query tab no longer stalls every few seconds while the open tabs are saved.
- Switching back to the window no longer flashes white while it redraws; the background is the theme's.

## 1.1.0

### New

- Schema compare also compares views, procedures, functions, triggers and events. Missing ones are created, changed ones are dropped and created again (Postgres routines are replaced overload by overload), and ones only in the target can be dropped. MySQL definers and database names are ignored when comparing. Buttons above the list tick or untick each kind.
- Ctrl+Tab and Ctrl+Shift+Tab switch to the next and previous tab.

### Changed

- JSON cells open in the viewer on double-click; a single click only selects the cell.
- The table toolbar moves its buttons to a second row when they don't fit, instead of squeezing their labels.
- The production / read-only banner under the tab bar and the connection name next to the table name are gone. Confirm and read-only connections still guard every change.

### Fixed

- Searching the objects pane after scrolling down left the matches out of view; the list now scrolls back to the top.

## 1.0.0

Nidoran's first stable release: one keyboard-first app for Postgres, MySQL/MariaDB, SQLite, Redis and MongoDB on Linux, Windows and Android.

### What 1.0 includes

- **Browse and edit**: a paged grid with per-column filters, sorting, grouping and aggregates. Edits are previewed as SQL, run in one transaction, and the last save can be undone. The grid also has form and card views, a Details panel that follows foreign keys both ways, and column profiles.
- **Query**: an editor with autocomplete, snippets, formatting and parameters. Each tab keeps its own session, so transactions persist and long queries can be cancelled on the server. There are visual explain plans with index suggestions, searchable history with stars and diffs, charts, and notebooks you can export to HTML.
- **Write preview**: see how many rows an `UPDATE` or `DELETE` matches and each row before and after, in a transaction that is always rolled back.
- **Tools**: schema compare with ordered migration scripts, data compare and sync, a health dashboard, server activity, whole-database search, import/export (CSV, TSV, JSON, Excel, SQL), dump and restore, schema docs, and a local scratch database.
- **Connections**: SSH tunnels through bastions, TLS with client certificates, per-connection safety modes (Off, Confirm, Read-only), projects and colours, and import from DbGate.
- **Workflow**: a command palette, Ctrl+P / Ctrl+F pickers, split view, watch mode, restored tabs, reopening closed tabs, and recent work on the welcome page.
- **Optional AI assistant**: off by default and used with your own Anthropic API key. It writes queries and explains errors and plans, and never sends row data.
- **Self-updating** on every platform, with downloads checked against the release's SHA-256 sums.

### New since 0.10

- Follows the system's light/dark setting, with a theme for each (on by default).
- Ctrl+V with a range selected fills every selected cell, repeating the copied block like a spreadsheet.
- The AppImage carries update information for AppImageUpdate.

### Fixed since 0.10

- Testing a Redis connection could show an SQL error.
- Test and Connect now open connections the same way for every engine. Test reports "Connection OK" when the server gives no version, and closes what it opened (MongoDB clients included) before the SSH tunnel drops.
- On Linux the native colour picker no longer closes itself while a connection's colour is being picked.
- Several layout fixes on phones.

## Earlier versions

Notes for 0.1 to 0.10 are on the [releases page](https://github.com/Immernachtreich/nidoran/releases).
