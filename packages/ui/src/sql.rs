//! SQL text helpers for the query editor: a tokenizer for highlighting,
//! context-aware autocomplete, and formatting.

use crate::db::{Engine, SchemaTable, TableRef};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Keyword,
    Type,
    Function,
    Ident,
    /// `"name"` or `` `name` ``
    Quoted,
    Str,
    Number,
    Comment,
    /// `$1`, `?`, `:name`
    Param,
    Punct,
    Space,
}

impl Kind {
    /// CSS class for highlighting.
    pub fn class(self) -> &'static str {
        match self {
            Kind::Keyword => "sx-kw",
            Kind::Type => "sx-type",
            Kind::Function => "sx-fn",
            Kind::Ident | Kind::Quoted => "sx-id",
            Kind::Str => "sx-str",
            Kind::Number => "sx-num",
            Kind::Comment => "sx-cmt",
            Kind::Param => "sx-param",
            Kind::Punct => "sx-punct",
            Kind::Space => "",
        }
    }
}

/// A token as a byte range of the source.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Token {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
}

const KEYWORDS: &[&str] = &[
    "ADD", "ALL", "ALTER", "ANALYZE", "AND", "ANY", "AS", "ASC", "BEGIN", "BETWEEN", "BY", "CASCADE", "CASE",
    "CHECK", "COLUMN", "COMMIT", "CONSTRAINT", "CREATE", "CROSS", "CURRENT_DATE", "CURRENT_TIMESTAMP", "DATABASE",
    "DEFAULT", "DELETE", "DESC", "DESCRIBE", "DISTINCT", "DO", "DROP", "ELSE", "END", "EXCEPT", "EXISTS", "EXPLAIN",
    "FALSE", "FETCH", "FOREIGN", "FROM", "FULL", "GRANT", "GROUP", "HAVING", "IF", "ILIKE", "IN", "INDEX", "INNER",
    "INSERT", "INTERSECT", "INTO", "IS", "JOIN", "KEY", "LATERAL", "LEFT", "LIKE", "LIMIT", "NATURAL", "NOT",
    "NOTHING", "NULL", "NULLS", "OFFSET", "ON", "OR", "ORDER", "OUTER", "OVER", "PARTITION", "PRIMARY",
    "PROCEDURE", "REFERENCES", "RETURNING", "REVOKE", "RIGHT", "ROLLBACK", "SCHEMA", "SELECT", "SET", "SHOW",
    "TABLE", "THEN", "TO", "TRANSACTION", "TRIGGER", "TRUE", "TRUNCATE", "UNION", "UNIQUE", "UPDATE", "USE",
    "USING", "VALUES", "VIEW", "WHEN", "WHERE", "WINDOW", "WITH",
];

const TYPES: &[&str] = &[
    "BIGINT", "BIGSERIAL", "BINARY", "BLOB", "BOOL", "BOOLEAN", "BYTEA", "CHAR", "DATE", "DATETIME", "DECIMAL",
    "DOUBLE", "ENUM", "FLOAT", "INT", "INTEGER", "INTERVAL", "JSON", "JSONB", "NUMERIC", "REAL", "SERIAL",
    "SMALLINT", "TEXT", "TIME", "TIMESTAMP", "TIMESTAMPTZ", "TINYINT", "UUID", "VARBINARY", "VARCHAR",
];

/// Keywords after which a table name is expected.
const TABLE_CONTEXT: &[&str] = &["FROM", "JOIN", "INTO", "UPDATE", "TABLE", "DESCRIBE"];

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn is_keyword(word: &str) -> bool {
    KEYWORDS.iter().any(|k| k.eq_ignore_ascii_case(word))
}

/// Length of the dollar-quoted string `rest` starts with (`$$…$$` or `$tag$…$tag$`),
/// to the end of the text when unterminated.
fn dollar_quoted(rest: &str) -> Option<usize> {
    let body = rest.strip_prefix('$')?;
    let tag_len = body.find('$')?;
    let tag = &body[..tag_len];
    if !tag.chars().enumerate().all(|(i, c)| if i == 0 { is_ident_start(c) } else { c.is_alphanumeric() || c == '_' }) {
        return None;
    }
    let open = tag_len + 2;
    let close = &rest[..open];
    Some(rest[open..].find(close).map_or(rest.len(), |i| open + i + close.len()))
}

/// Split `sql` into tokens covering every byte. Unterminated strings and comments
/// run to the end, which is what the user sees while typing them.
pub fn tokenize(sql: &str) -> Vec<Token> {
    tokenize_as(sql, true)
}

/// [`tokenize`] with MySQL's lexing (`mysql`: `#` comments, `\` escapes in strings) or
/// standard SQL's (Postgres with standard_conforming_strings, SQLite), where `#` is an
/// operator and `\` an ordinary character. The safety checks ([`writes`], [`risky`],
/// [`read_only`]) look at both, so a statement hidden by one reading is still seen.
pub fn tokenize_as(sql: &str, mysql: bool) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut chars = sql.char_indices().peekable();
    // Byte offset just past the char at `i`, or the end.
    let next_at = |chars: &mut std::iter::Peekable<std::str::CharIndices>| chars.peek().map_or(sql.len(), |&(i, _)| i);
    while let Some((start, c)) = chars.next() {
        let rest = &sql[start..];
        let kind = if c.is_whitespace() {
            while chars.next_if(|&(_, c)| c.is_whitespace()).is_some() {}
            Kind::Space
        } else if rest.starts_with("--") || (mysql && c == '#') {
            while chars.next_if(|&(_, c)| c != '\n').is_some() {}
            Kind::Comment
        } else if let Some(body) = rest.strip_prefix("/*") {
            let end = body.find("*/").map_or(sql.len(), |i| start + 2 + i + 2);
            while chars.next_if(|&(i, _)| i < end).is_some() {}
            Kind::Comment
        } else if matches!(c, '\'' | '"' | '`') {
            // A doubled quote is an escaped quote, so keep going past it.
            loop {
                match chars.next() {
                    Some((_, q)) if q == c => {
                        if chars.next_if(|&(_, n)| n == c).is_none() {
                            break;
                        }
                    }
                    Some((_, '\\')) if mysql && c == '\'' => {
                        chars.next();
                    }
                    Some(_) => {}
                    None => break,
                }
            }
            if c == '\'' { Kind::Str } else { Kind::Quoted }
        } else if let Some(len) = dollar_quoted(rest) {
            // Postgres `$$ … $$` / `$tag$ … $tag$`: a string, `;` inside doesn't split.
            while chars.next_if(|&(i, _)| i < start + len).is_some() {}
            Kind::Str
        } else if c.is_ascii_digit() || (c == '.' && rest[1..].starts_with(|n: char| n.is_ascii_digit())) {
            while chars.next_if(|&(_, c)| c.is_ascii_alphanumeric() || c == '.').is_some() {}
            Kind::Number
        // `::` is a Postgres cast, not a `:name` parameter.
        } else if (c == '$' || (c == ':' && !sql[..start].ends_with(':')))
            && rest[1..].starts_with(|n: char| is_ident_char(n))
        {
            while chars.next_if(|&(_, c)| is_ident_char(c)).is_some() {}
            Kind::Param
        } else if c == '?' {
            Kind::Param
        } else if is_ident_start(c) {
            while chars.next_if(|&(_, c)| is_ident_char(c)).is_some() {}
            let word = &sql[start..next_at(&mut chars)];
            if is_keyword(word) {
                Kind::Keyword
            } else if TYPES.iter().any(|t| t.eq_ignore_ascii_case(word)) {
                Kind::Type
            } else {
                Kind::Ident
            }
        } else {
            Kind::Punct
        };
        tokens.push(Token { kind, start, end: next_at(&mut chars) });
    }
    // A name directly followed by `(` is a function call.
    for i in 0..tokens.len() {
        if tokens[i].kind == Kind::Ident && tokens.get(i + 1).is_some_and(|t| &sql[t.start..t.end] == "(") {
            tokens[i].kind = Kind::Function;
        }
    }
    tokens
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ItemKind {
    Table,
    Column,
    Keyword,
    /// A snippet (name, body); `{{placeholders}}` in its body are stops for Tab.
    Snippet,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Item {
    pub label: String,
    /// Text that replaces the typed prefix.
    pub insert: String,
    /// Column type, or the table a column belongs to.
    pub detail: String,
    pub kind: ItemKind,
}

/// Suggestions for the word ending at the cursor; it spans `start..cursor`.
#[derive(Clone, PartialEq, Debug)]
pub struct Completion {
    pub start: usize,
    pub items: Vec<Item>,
}

const MAX_ITEMS: usize = 60;

/// Suggest tables, columns and keywords for the word being typed at byte `cursor`.
/// After `alias.` or `table.` only that table's columns are offered. `force`
/// (Ctrl+Space) also suggests with nothing typed yet.
pub fn complete(
    sql: &str,
    cursor: usize,
    tables: &[SchemaTable],
    engine: Engine,
    force: bool,
    snippets: &[(String, String)],
) -> Option<Completion> {
    let tokens = tokenize(sql);
    // No suggestions inside strings or comments.
    let inside = tokens.iter().any(|t| {
        matches!(t.kind, Kind::Str | Kind::Comment | Kind::Quoted)
            && t.start < cursor
            && (cursor < t.end || (cursor == t.end && !is_closed(&sql[t.start..t.end])))
    });
    if inside {
        return None;
    }
    let start = sql[..cursor].char_indices().rev().take_while(|&(_, c)| is_ident_char(c)).last().map_or(cursor, |(i, _)| i);
    let prefix = &sql[start..cursor];
    if prefix.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let lower = prefix.to_lowercase();
    let matches = |label: &str| label.to_lowercase().starts_with(&lower);
    // Significant tokens before the word being typed.
    let before: Vec<&Token> =
        tokens.iter().filter(|t| t.end <= start && !matches!(t.kind, Kind::Space | Kind::Comment)).collect();
    let text = |t: &Token| unquote(&sql[t.start..t.end]);

    let mut items = Vec::new();
    if before.last().is_some_and(|t| &sql[t.start..t.end] == ".") {
        // `qualifier.` : columns of that table or alias, or tables of that schema.
        let qualifier = before.iter().rev().nth(1).filter(|t| matches!(t.kind, Kind::Ident | Kind::Quoted))?;
        let qualifier = text(qualifier).to_lowercase();
        let aliases = aliases(sql, &tokens, tables);
        if let Some(&t) = aliases.iter().find(|(a, _)| *a == qualifier).map(|(_, t)| t) {
            for c in tables[t].columns.iter().filter(|c| matches(&c.name)) {
                items.push(Item {
                    label: c.name.clone(),
                    insert: quote(&c.name, engine),
                    detail: c.data_type.clone(),
                    kind: ItemKind::Column,
                });
            }
        } else {
            for t in tables.iter().filter(|t| t.schema.as_deref().is_some_and(|s| s.to_lowercase() == qualifier)) {
                if matches(&t.name) {
                    items.push(table_item(t, engine, false));
                }
            }
        }
    } else {
        if prefix.is_empty() && !force {
            return None;
        }
        let wants_table = before
            .last()
            .is_some_and(|t| t.kind == Kind::Keyword && TABLE_CONTEXT.iter().any(|k| k.eq_ignore_ascii_case(&sql[t.start..t.end])));
        // Snippets first, by name, where a statement can start.
        if !wants_table && !prefix.is_empty() {
            for (name, body) in snippets.iter().filter(|(n, _)| n.to_lowercase().starts_with(&lower)) {
                let detail = body.lines().next().unwrap_or_default().to_string();
                items.push(Item { label: name.clone(), insert: body.clone(), detail, kind: ItemKind::Snippet });
            }
        }
        let qualify = tables.iter().filter_map(|t| t.schema.as_deref()).any(|s| s != "public");
        let table_items = tables.iter().filter(|t| matches(&t.name)).map(|t| table_item(t, engine, qualify));
        if wants_table {
            items.extend(table_items);
        } else {
            // Columns of the tables this query names, or of every table if it names none.
            let named: Vec<usize> = aliases(sql, &tokens, tables).into_iter().map(|(_, t)| t).collect();
            let sources: Vec<usize> = if named.is_empty() { (0..tables.len()).collect() } else { named };
            let mut seen = std::collections::HashSet::new();
            for &t in &sources {
                for c in tables[t].columns.iter().filter(|c| matches(&c.name)) {
                    if seen.insert(c.name.to_lowercase()) {
                        items.push(Item {
                            label: c.name.clone(),
                            insert: quote(&c.name, engine),
                            detail: tables[t].name.clone(),
                            kind: ItemKind::Column,
                        });
                    }
                }
            }
            items.extend(table_items);
            // Match the case the user is typing in.
            let lowercase = !prefix.is_empty() && prefix.chars().all(|c| !c.is_uppercase());
            for k in KEYWORDS.iter().filter(|k| matches(k)) {
                let insert = if lowercase { k.to_lowercase() } else { k.to_string() };
                items.push(Item { label: k.to_string(), insert, detail: String::new(), kind: ItemKind::Keyword });
            }
        }
    }
    items.truncate(MAX_ITEMS);
    // Nothing to offer once the word is already complete.
    if items.is_empty() || (items.len() == 1 && items[0].insert == prefix) {
        return None;
    }
    Some(Completion { start, items })
}

fn table_item(t: &SchemaTable, engine: Engine, qualify: bool) -> Item {
    let name = quote(&t.name, engine);
    let insert = match (&t.schema, qualify) {
        (Some(schema), true) if schema != "public" => format!("{}.{name}", quote(schema, engine)),
        _ => name,
    };
    let detail = t.schema.clone().unwrap_or_else(|| "table".into());
    Item { label: t.name.clone(), insert, detail, kind: ItemKind::Table }
}

/// Names that refer to a table in this query: table names themselves and their aliases
/// (`FROM users u`, `JOIN orders AS o`), lowercased, with the index into `tables`.
fn aliases(sql: &str, tokens: &[Token], tables: &[SchemaTable]) -> Vec<(String, usize)> {
    let words: Vec<&Token> = tokens.iter().filter(|t| !matches!(t.kind, Kind::Space | Kind::Comment)).collect();
    let mut out = Vec::new();
    for (i, t) in words.iter().enumerate() {
        if !matches!(t.kind, Kind::Ident | Kind::Quoted | Kind::Type) {
            continue;
        }
        let name = unquote(&sql[t.start..t.end]).to_lowercase();
        // `schema.table`: the schema part isn't a table.
        if words.get(i + 1).is_some_and(|n| &sql[n.start..n.end] == ".") {
            continue;
        }
        let schema = (i >= 2 && &sql[words[i - 1].start..words[i - 1].end] == ".")
            .then(|| unquote(&sql[words[i - 2].start..words[i - 2].end]).to_lowercase());
        let Some(index) = tables.iter().position(|tb| {
            tb.name.to_lowercase() == name
                && schema.as_ref().is_none_or(|s| tb.schema.as_ref().is_some_and(|ts| ts.to_lowercase() == *s))
        }) else {
            continue;
        };
        out.push((name, index));
        let mut next = words.get(i + 1);
        if next.is_some_and(|n| sql[n.start..n.end].eq_ignore_ascii_case("AS")) {
            next = words.get(i + 2);
        }
        if let Some(n) = next.filter(|n| matches!(n.kind, Kind::Ident | Kind::Quoted)) {
            out.push((unquote(&sql[n.start..n.end]).to_lowercase(), index));
        }
    }
    out
}

fn is_closed(token: &str) -> bool {
    match token.chars().next() {
        Some(q @ ('\'' | '"' | '`')) => token.len() >= 2 && token.ends_with(q),
        _ => token.starts_with("--") || token.starts_with('#') || (token.starts_with("/*") && token.len() >= 4 && token.ends_with("*/")),
    }
}

fn unquote(name: &str) -> String {
    match name.chars().next() {
        Some(q @ ('"' | '`')) => name.trim_matches(q).replace(&format!("{q}{q}"), &q.to_string()),
        _ => name.to_string(),
    }
}

/// Quote a name only when the engine needs it to keep its spelling.
fn quote(name: &str, engine: Engine) -> String {
    let plain = name.starts_with(is_ident_start)
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        // Postgres folds unquoted names to lowercase.
        && (engine != Engine::Postgres || !name.chars().any(|c| c.is_uppercase()))
        && !is_keyword(name);
    match (plain, engine) {
        (true, _) => name.to_string(),
        (false, Engine::MySql) => format!("`{}`", name.replace('`', "``")),
        (false, _) => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

/// A starter query for a table: its first 100 rows.
pub fn select_from(table: &TableRef, engine: Engine) -> String {
    let name = quote(&table.name, engine);
    let relation = match (&table.schema, engine) {
        (Some(schema), _) => format!("{}.{name}", quote(schema, engine)),
        // Attached SQLite databases need the prefix; MySQL runs in the tab's database.
        (None, Engine::Sqlite) if table.database != "main" => format!("{}.{name}", quote(&table.database, engine)),
        _ => name,
    };
    format!("SELECT *\nFROM {relation}\nLIMIT 100;")
}

/// Pretty-print `sql`: one clause per line, uppercase keywords.
pub fn format(sql: &str, engine: Engine) -> String {
    let options = sqlformat::FormatOptions {
        uppercase: Some(true),
        lines_between_queries: 2,
        dialect: if engine == Engine::Postgres { sqlformat::Dialect::PostgreSql } else { sqlformat::Dialect::Generic },
        ..Default::default()
    };
    sqlformat::format(sql, &sqlformat::QueryParams::None, &options)
}

/// Byte offset in `s` of UTF-16 offset `n` (what the browser reports for the caret).
pub fn utf16_to_byte(s: &str, n: usize) -> usize {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        if units >= n {
            return i;
        }
        units += c.len_utf16();
    }
    s.len()
}

/// UTF-16 offset of byte offset `b` in `s`.
pub fn byte_to_utf16(s: &str, b: usize) -> usize {
    s[..b.min(s.len())].chars().map(char::len_utf16).sum()
}

// ---------------------------------------------------------------------------
// Statements, parameters and editor helpers
// ---------------------------------------------------------------------------

/// Byte ranges of the statements in `sql`, split at `;` outside strings and comments.
/// Each range is trimmed and keeps its `;`; blank or comment-only pieces are left out.
/// Postgres `$$` bodies are strings, so their `;` don't split. In a `CREATE` statement,
/// `;` between `BEGIN`/`CASE` and their `END` don't split either (MySQL routines, SQLite
/// triggers). A MySQL `DELIMITER x` line changes the delimiter: those lines are left out,
/// and so is the custom delimiter (see [`strip_delimiters`]).
pub fn statements(sql: &str) -> Vec<std::ops::Range<usize>> {
    statements_as(sql, true)
}

/// [`statements`] with the given lexing (see [`tokenize_as`]).
pub fn statements_as(sql: &str, mysql: bool) -> Vec<std::ops::Range<usize>> {
    let tokens = tokenize_as(sql, mysql);
    let mut out = Vec::new();
    let mut has_code = false;
    let mut first_code: Option<usize> = None;
    // Words of the current statement, upper-cased, for the BEGIN … END depth.
    let mut first_word: Option<String> = None;
    let mut depth = 0usize;
    let mut delimiter = ";".to_string();
    let mut skip_to = 0usize;
    let mut i = 0;
    while i < tokens.len() {
        let t = tokens[i];
        i += 1;
        if t.start < skip_to {
            continue;
        }
        let word = &sql[t.start..t.end];
        // `DELIMITER x` at the start of a statement, up to the end of its line.
        if !has_code && word.eq_ignore_ascii_case("delimiter") {
            let line_end = sql[t.end..].find('\n').map_or(sql.len(), |n| t.end + n);
            let value = sql[t.end..line_end].trim();
            if !value.is_empty() {
                delimiter = value.to_string();
                skip_to = line_end;
                continue;
            }
        }
        // A custom delimiter can be several tokens (`//`, `$$`): match it in the text.
        let at_delimiter = if delimiter == ";" {
            t.kind == Kind::Punct && word == ";"
        } else {
            !matches!(t.kind, Kind::Str | Kind::Comment | Kind::Quoted) && sql[t.start..].starts_with(delimiter.as_str())
        };
        if at_delimiter && depth == 0 {
            if has_code {
                let end = if delimiter == ";" { t.end } else { sql[..t.start].trim_end().len() };
                out.push(first_code.unwrap_or(t.start)..end);
            }
            skip_to = t.start + delimiter.len();
            has_code = false;
            first_code = None;
            first_word = None;
            continue;
        }
        if matches!(t.kind, Kind::Space | Kind::Comment) {
            continue;
        }
        has_code = true;
        first_code.get_or_insert(t.start);
        if matches!(t.kind, Kind::Keyword | Kind::Ident) {
            let upper = word.to_ascii_uppercase();
            if first_word.is_none() {
                first_word = Some(upper.clone());
            }
            if first_word.as_deref() == Some("CREATE") {
                match upper.as_str() {
                    "BEGIN" | "CASE" => depth += 1,
                    "END" => {
                        // END IF / END LOOP … close blocks that weren't counted.
                        let next = tokens[i..]
                            .iter()
                            .find(|n| !matches!(n.kind, Kind::Space | Kind::Comment))
                            .map(|n| sql[n.start..n.end].to_ascii_uppercase());
                        if !matches!(next.as_deref(), Some("IF" | "LOOP" | "WHILE" | "REPEAT" | "FOR")) {
                            depth = depth.saturating_sub(1);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    if has_code {
        out.push(first_code.unwrap_or(0)..sql.trim_end().len());
    }
    out
}

/// `sql` without MySQL `DELIMITER` lines, each custom delimiter turned into `;`. Byte
/// offsets and lines stay the same (blanked with spaces), so error lines still match.
/// The server parses compound statements itself; `DELIMITER` is only for clients.
pub fn strip_delimiters(sql: &str) -> String {
    if !sql.lines().any(|l| l.trim_start().get(..10).is_some_and(|w| w.eq_ignore_ascii_case("delimiter "))) {
        return sql.to_string();
    }
    let mut out = String::with_capacity(sql.len());
    let mut delimiter = ";".to_string();
    for line in sql.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        let trimmed = body.trim_start();
        if trimmed.get(..10).is_some_and(|w| w.eq_ignore_ascii_case("delimiter ")) && !trimmed[10..].trim().is_empty() {
            delimiter = trimmed[10..].trim().to_string();
            out.push_str(&" ".repeat(body.len()));
            out.push_str(&line[body.len()..]);
            continue;
        }
        if delimiter == ";" {
            out.push_str(line);
            continue;
        }
        // Replace the delimiter outside strings and comments.
        let tokens = tokenize(line);
        let mut last = 0;
        let mut skip_to = 0;
        for t in &tokens {
            if t.start < skip_to || matches!(t.kind, Kind::Str | Kind::Comment | Kind::Quoted) {
                continue;
            }
            if line[t.start..].starts_with(delimiter.as_str()) {
                out.push_str(&line[last..t.start]);
                out.push(';');
                out.push_str(&" ".repeat(delimiter.len() - 1));
                last = t.start + delimiter.len();
                skip_to = last;
            }
        }
        out.push_str(&line[last..]);
    }
    out
}

/// Whether running `sql` opens (`Some(true)`) or ends (`Some(false)`) a transaction, by
/// its last transaction statement: BEGIN / START TRANSACTION, COMMIT / END / ROLLBACK
/// (not ROLLBACK TO a savepoint). On MySQL, DDL also commits implicitly.
pub fn transaction_effect(sql: &str, engine: Engine) -> Option<bool> {
    let mut effect = None;
    for range in statements(sql) {
        let text = &sql[range];
        let words: Vec<String> = tokenize(text)
            .iter()
            .filter(|t| matches!(t.kind, Kind::Keyword | Kind::Ident))
            .take(3)
            .map(|t| text[t.start..t.end].to_ascii_uppercase())
            .collect();
        let w = |i: usize| words.get(i).map(String::as_str);
        let rollback_to = w(1) == Some("TO") || w(2) == Some("TO");
        match (w(0), w(1)) {
            (Some("BEGIN"), _) | (Some("START"), Some("TRANSACTION")) => effect = Some(true),
            (Some("ROLLBACK"), _) if rollback_to => {}
            (Some("COMMIT" | "ROLLBACK" | "END" | "ABORT"), _) => effect = Some(false),
            (Some("CREATE" | "ALTER" | "DROP" | "TRUNCATE" | "RENAME"), _) if engine == Engine::MySql => effect = Some(false),
            _ => {}
        }
    }
    effect
}

/// The statement the caret is in, or the one just before it when it sits between two.
pub fn statement_at(sql: &str, cursor: usize) -> Option<std::ops::Range<usize>> {
    let all = statements(sql);
    all.iter().rev().find(|r| r.start <= cursor).or(all.first()).cloned()
}

/// Parameters in `sql`, each once, in order: `$1`, `:name`, and `?` (numbered `?1`, `?2`…).
/// Postgres uses `?` as a JSON operator, so there it doesn't count.
pub fn params(sql: &str, engine: Engine) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut questions = 0;
    for t in tokenize(sql).iter().filter(|t| t.kind == Kind::Param) {
        let text = &sql[t.start..t.end];
        let name = if text == "?" {
            if engine == Engine::Postgres {
                continue;
            }
            questions += 1;
            format!("?{questions}")
        } else {
            text.to_string()
        };
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// `sql` with each parameter replaced by its value as a literal: `NULL` stays NULL,
/// numbers stay bare, anything else becomes a quoted string.
pub fn bind_params(sql: &str, engine: Engine, values: &std::collections::HashMap<String, String>) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut questions = 0;
    let mut last = 0;
    for t in tokenize(sql).iter().filter(|t| t.kind == Kind::Param) {
        let text = &sql[t.start..t.end];
        let name = if text == "?" {
            if engine == Engine::Postgres {
                continue;
            }
            questions += 1;
            format!("?{questions}")
        } else {
            text.to_string()
        };
        let Some(value) = values.get(&name) else { continue };
        out.push_str(&sql[last..t.start]);
        out.push_str(&literal(value, engine));
        last = t.end;
    }
    out.push_str(&sql[last..]);
    out
}

fn literal(value: &str, engine: Engine) -> String {
    let v = value.trim();
    if v.eq_ignore_ascii_case("null") {
        "NULL".into()
    } else if !v.is_empty() && v.parse::<f64>().is_ok() && !v.contains(['x', 'X', 'i', 'I', 'n', 'N']) {
        v.into()
    } else if engine == Engine::MySql {
        format!("'{}'", value.replace('\\', "\\\\").replace('\'', "''"))
    } else {
        format!("'{}'", value.replace('\'', "''"))
    }
}

/// The words (keywords, names, quoted names) of each statement of `sql`, under MySQL's
/// lexing and then standard SQL's (see [`tokenize_as`]). `EXPLAIN ANALYZE <statement>`
/// runs the statement, so it reads as that statement.
fn statement_words(sql: &str) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    for mysql in [true, false] {
        for range in statements_as(sql, mysql) {
            let text = &sql[range];
            let mut words: Vec<String> = tokenize_as(text, mysql)
                .iter()
                .filter(|t| matches!(t.kind, Kind::Keyword | Kind::Ident | Kind::Quoted))
                .map(|t| text[t.start..t.end].to_string())
                .collect();
            let upper = |w: &String| w.to_ascii_uppercase();
            if words.first().map(upper).as_deref() == Some("EXPLAIN")
                && words.iter().any(|w| matches!(upper(w).as_str(), "ANALYZE" | "ANALYSE"))
            {
                const VERBS: [&str; 6] = ["INSERT", "UPDATE", "DELETE", "MERGE", "CREATE", "WITH"];
                if let Some(at) = words.iter().position(|w| VERBS.contains(&upper(w).as_str())) {
                    words.drain(..at);
                }
            }
            if !words.is_empty() {
                out.push(words);
            }
        }
    }
    out
}

/// Each item once, in first-seen order.
fn dedup(list: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    list.into_iter().filter(|x| seen.insert(x.clone())).collect()
}

/// Why running `sql` could lose data: one line per DROP, TRUNCATE, or DELETE/UPDATE
/// without a WHERE.
pub fn risky(sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    for words in statement_words(sql) {
        let first = words[0].to_ascii_uppercase();
        let has_where = words.iter().any(|w| w.eq_ignore_ascii_case("WHERE"));
        let head = words.iter().take(4).cloned().collect::<Vec<_>>().join(" ");
        match first.as_str() {
            "DROP" | "TRUNCATE" => out.push(head),
            "DELETE" | "UPDATE" if !has_where => out.push(format!("{head}… without WHERE: affects every row")),
            _ => {}
        }
    }
    dedup(out)
}

/// Statements of `sql` that change data or schema, as their first few words.
pub fn writes(sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    for words in statement_words(sql) {
        let first = words[0].to_ascii_uppercase();
        let modifies_in_cte = first == "WITH"
            && words.iter().any(|w| matches!(w.to_ascii_uppercase().as_str(), "INSERT" | "UPDATE" | "DELETE" | "MERGE"));
        let writes = modifies_in_cte
            || matches!(
                first.as_str(),
                "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "REPLACE" | "UPSERT" | "CREATE" | "ALTER" | "DROP" | "TRUNCATE"
                    | "RENAME" | "GRANT" | "REVOKE" | "CALL" | "DO" | "COPY" | "LOAD" | "VACUUM" | "REINDEX" | "CLUSTER"
                    | "COMMENT" | "IMPORT" | "ATTACH" | "DETACH"
            );
        if writes {
            out.push(words.iter().take(4).cloned().collect::<Vec<_>>().join(" "));
        }
    }
    dedup(out)
}

/// Whether `sql` only reads: every statement is a SELECT, SHOW, EXPLAIN… with no
/// INSERT/UPDATE/DELETE inside (a Postgres CTE can modify data). Such a query is safe
/// to run again, e.g. to fetch more rows.
pub fn read_only(sql: &str) -> bool {
    let all = statement_words(sql);
    !all.is_empty()
        && all.into_iter().all(|words| {
            let words: Vec<String> = words.iter().map(|w| w.to_ascii_uppercase()).collect();
            let reads = matches!(
                words.first().map(String::as_str),
                Some("SELECT" | "WITH" | "SHOW" | "EXPLAIN" | "DESCRIBE" | "DESC" | "PRAGMA" | "VALUES" | "TABLE")
            );
            reads
                && !words.iter().any(|w| {
                    matches!(w.as_str(), "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "INTO" | "ANALYZE" | "ANALYSE")
                })
        })
}

/// Whether `sql` may change tables or columns, so autocomplete should reload.
pub fn changes_schema(sql: &str) -> bool {
    statements(sql).into_iter().any(|r| {
        let first = sql[r].split_whitespace().next().unwrap_or("").to_ascii_uppercase();
        matches!(first.as_str(), "CREATE" | "ALTER" | "DROP" | "RENAME")
    })
}

/// The bracket next to the caret and its partner, as byte offsets. Brackets in strings
/// and comments don't count.
pub fn bracket_pair(sql: &str, tokens: &[Token], cursor: usize) -> Option<(usize, usize)> {
    let is_bracket = |t: &Token| t.kind == Kind::Punct && matches!(&sql[t.start..t.end], "(" | ")" | "[" | "]" | "{" | "}");
    // Prefer the bracket just before the caret, then the one after it.
    let at = tokens
        .iter()
        .position(|t| t.end == cursor && is_bracket(t))
        .or_else(|| tokens.iter().position(|t| t.start == cursor && is_bracket(t)))?;
    let open = &sql[tokens[at].start..tokens[at].end];
    let (partner, forward) = match open {
        "(" => (")", true),
        "[" => ("]", true),
        "{" => ("}", true),
        ")" => ("(", false),
        "]" => ("[", false),
        _ => ("{", false),
    };
    let mut depth = 0;
    let order: Box<dyn Iterator<Item = usize>> =
        if forward { Box::new(at + 1..tokens.len()) } else { Box::new((0..at).rev()) };
    for i in order {
        let t = &tokens[i];
        if t.kind != Kind::Punct {
            continue;
        }
        match &sql[t.start..t.end] {
            s if s == open => depth += 1,
            s if s == partner && depth == 0 => return Some((tokens[at].start, t.start)),
            s if s == partner => depth -= 1,
            _ => {}
        }
    }
    None
}

/// Byte ranges of every match of `needle`, optionally ignoring case (ASCII and Unicode
/// letters whose case forms have the same length).
pub fn find_all(haystack: &str, needle: &str, match_case: bool) -> Vec<std::ops::Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    let (h, n) = if match_case {
        (haystack.to_string(), needle.to_string())
    } else {
        (haystack.to_lowercase(), needle.to_lowercase())
    };
    // Lowercasing can change byte lengths; then offsets wouldn't map back, so match exactly.
    if h.len() != haystack.len() || n.len() != needle.len() {
        return haystack.match_indices(needle).map(|(i, m)| i..i + m.len()).collect();
    }
    h.match_indices(&n).map(|(i, m)| i..i + m.len()).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn safety_checks_see_statements_either_lexing_hides() {
        // Postgres: `#>>` is an operator, not a comment.
        let pg = "SELECT data #>> '{a}' FROM t; DELETE FROM t;";
        assert!(!writes(pg).is_empty() && !risky(pg).is_empty() && !read_only(pg));
        // Standard SQL: a backslash doesn't escape the quote.
        let std = "SELECT 'C:\\'; DELETE FROM t; --'";
        assert!(!writes(std).is_empty() && !read_only(std));
        // MySQL: it does.
        let my = "SELECT 'it\\'s'; DELETE FROM t; -- '";
        assert!(!writes(my).is_empty() && !read_only(my));
        // EXPLAIN ANALYZE runs the statement; plain EXPLAIN only reads.
        assert_eq!(writes("EXPLAIN ANALYZE DELETE FROM t").len(), 1);
        assert!(!risky("EXPLAIN (ANALYZE, BUFFERS) DELETE FROM t").is_empty());
        assert!(writes("EXPLAIN SELECT 1").is_empty() && read_only("EXPLAIN SELECT 1"));
        // A plain statement isn't reported twice.
        assert_eq!(writes("DELETE FROM t WHERE id = 1").len(), 1);
    }

    use super::*;
    use crate::db::Column;

    fn schema() -> Vec<SchemaTable> {
        let col = |name: &str, data_type: &str| Column { name: name.into(), data_type: data_type.into() };
        vec![
            SchemaTable {
                schema: Some("public".into()),
                name: "orders".into(),
                columns: vec![col("id", "integer"), col("user_id", "integer"), col("total", "numeric")],
            },
            SchemaTable {
                schema: Some("public".into()),
                name: "users".into(),
                columns: vec![col("id", "integer"), col("email", "text"), col("CreatedAt", "timestamp")],
            },
        ]
    }

    fn labels(sql: &str, force: bool) -> Vec<String> {
        let cursor = sql.find('|').expect("cursor marker");
        let sql = sql.replace('|', "");
        complete(&sql, cursor, &schema(), Engine::Postgres, force, &[])
            .map(|c| c.items.into_iter().map(|i| i.insert).collect())
            .unwrap_or_default()
    }

    #[test]
    fn tokenizes() {
        let sql = "SELECT count(*), 'it''s' FROM \"T\" -- note\nWHERE x = $1";
        let kinds: Vec<(Kind, &str)> =
            tokenize(sql).into_iter().filter(|t| t.kind != Kind::Space).map(|t| (t.kind, &sql[t.start..t.end])).collect();
        assert_eq!(
            kinds,
            vec![
                (Kind::Keyword, "SELECT"),
                (Kind::Function, "count"),
                (Kind::Punct, "("),
                (Kind::Punct, "*"),
                (Kind::Punct, ")"),
                (Kind::Punct, ","),
                (Kind::Str, "'it''s'"),
                (Kind::Keyword, "FROM"),
                (Kind::Quoted, "\"T\""),
                (Kind::Comment, "-- note"),
                (Kind::Keyword, "WHERE"),
                (Kind::Ident, "x"),
                (Kind::Punct, "="),
                (Kind::Param, "$1"),
            ]
        );
        // Every byte is covered, even with multibyte text and an open string.
        let sql = "select 'héllo";
        let tokens = tokenize(sql);
        assert_eq!(tokens.last().map(|t| t.end), Some(sql.len()));
    }

    #[test]
    fn completes_by_context() {
        assert_eq!(labels("select * from o|", false), vec!["orders"]);
        // Alias resolves to its table's columns.
        assert_eq!(labels("select u.| from users u", false), vec!["id", "email", "\"CreatedAt\""]);
        assert_eq!(labels("select o.t| from orders as o", false), vec!["total"]);
        // Columns of the named tables come first, then tables, then keywords.
        assert_eq!(labels("select e| from users", false), vec!["email", "else", "end", "except", "exists", "explain"]);
        // Nothing typed: only on Ctrl+Space.
        assert!(labels("select |", false).is_empty());
        assert!(!labels("select |", true).is_empty());
        // Not inside strings, and not once the word is complete.
        assert!(labels("select 'us|", false).is_empty());
        assert!(labels("select * from orders|", false).is_empty());
    }

    #[test]
    fn starter_query() {
        let t = |schema: Option<&str>, database: &str, name: &str| TableRef {
            database: database.into(),
            schema: schema.map(Into::into),
            name: name.into(),
            display: name.into(),
        };
        assert_eq!(select_from(&t(Some("public"), "app", "Users"), Engine::Postgres), "SELECT *\nFROM public.\"Users\"\nLIMIT 100;");
        assert_eq!(select_from(&t(None, "app", "order"), Engine::MySql), "SELECT *\nFROM `order`\nLIMIT 100;");
        assert_eq!(select_from(&t(None, "aux", "logs"), Engine::Sqlite), "SELECT *\nFROM aux.logs\nLIMIT 100;");
    }

    #[test]
    fn utf16_offsets() {
        let s = "a😀b";
        assert_eq!(utf16_to_byte(s, 3), 5);
        assert_eq!(byte_to_utf16(s, 5), 3);
        assert_eq!(utf16_to_byte(s, 99), s.len());
    }

    #[test]
    fn formats() {
        assert_eq!(format("select a,b from t where a=1", Engine::Postgres), "SELECT\n  a,\n  b\nFROM\n  t\nWHERE\n  a = 1");
    }

    #[test]
    fn splits_statements_and_finds_the_one_at_the_caret() {
        let sql = "SELECT 1;\n-- note\nSELECT ';' ;\n\n  UPDATE t SET a = 1";
        let all: Vec<&str> = statements(sql).into_iter().map(|r| &sql[r]).collect();
        assert_eq!(all, ["SELECT 1;", "SELECT ';' ;", "UPDATE t SET a = 1"]);
        assert_eq!(&sql[statement_at(sql, 0).unwrap()], "SELECT 1;");
        assert_eq!(&sql[statement_at(sql, 10).unwrap()], "SELECT 1;", "between statements: the previous one");
        assert_eq!(&sql[statement_at(sql, sql.len()).unwrap()], "UPDATE t SET a = 1");
        assert_eq!(statement_at("  ", 1), None);
    }

    #[test]
    fn keeps_routine_bodies_in_one_statement() {
        let pg = "CREATE FUNCTION f() RETURNS int AS $$ BEGIN RETURN 1; END; $$ LANGUAGE plpgsql;\nSELECT f();";
        let all: Vec<&str> = statements(pg).into_iter().map(|r| &pg[r]).collect();
        assert_eq!(all.len(), 2, "{all:?}");
        let tagged = "DO $body$ BEGIN PERFORM 1; END $body$; SELECT 2";
        assert_eq!(statements(tagged).len(), 2);
        assert_eq!(params("SELECT $1, $$x$$", Engine::Postgres), ["$1"]);

        let trigger = "CREATE TRIGGER t AFTER INSERT ON a BEGIN SELECT 1; SELECT CASE WHEN 1 THEN 2 END; END;\nSELECT 3;";
        let all: Vec<&str> = statements(trigger).into_iter().map(|r| &trigger[r]).collect();
        assert_eq!(all, [&trigger[..trigger.find('\n').unwrap()], "SELECT 3;"]);

        let my = "DELIMITER //\nCREATE PROCEDURE p() BEGIN IF 1 THEN SELECT 1; END IF; END//\nDELIMITER ;\nCALL p();";
        let all: Vec<&str> = statements(my).into_iter().map(|r| &my[r]).collect();
        assert_eq!(all, ["CREATE PROCEDURE p() BEGIN IF 1 THEN SELECT 1; END IF; END", "CALL p();"]);
        let stripped = strip_delimiters(my);
        assert_eq!(stripped.len(), my.len());
        assert_eq!(stripped.lines().filter(|l| !l.trim().is_empty()).collect::<Vec<_>>(), [
            "CREATE PROCEDURE p() BEGIN IF 1 THEN SELECT 1; END IF; END; ",
            "CALL p();"
        ]);
        assert_eq!(strip_delimiters("SELECT 1"), "SELECT 1");
    }

    #[test]
    fn offers_snippets_by_name() {
        let snippets = vec![("sel".to_string(), "SELECT {{c}} FROM {{t}};".to_string())];
        let c = complete("se", 2, &[], Engine::Sqlite, false, &snippets).unwrap();
        assert_eq!(c.items[0].kind, ItemKind::Snippet);
        assert_eq!(c.items[0].insert, "SELECT {{c}} FROM {{t}};");
        let c = complete("SELECT * FROM se", 16, &[], Engine::Sqlite, false, &snippets);
        assert!(c.is_none_or(|c| c.items.iter().all(|i| i.kind != ItemKind::Snippet)), "not where a table goes");
    }

    #[test]
    fn lists_writing_statements() {
        assert_eq!(writes("select 1; update t set a = 1 where b; CREATE TABLE x (a int)"), ["update t set a", "CREATE TABLE x a"]);
        assert_eq!(writes("WITH d AS (DELETE FROM t) SELECT 1"), ["WITH d AS DELETE"]);
        assert!(writes("SELECT 1; BEGIN; COMMIT; SET search_path = x").is_empty());
    }

    #[test]
    fn tells_read_only_queries() {
        assert!(read_only("SELECT 1; show tables"));
        assert!(!read_only("SELECT 1; DELETE FROM t"));
        assert!(!read_only("WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d"));
        assert!(!read_only("SELECT * INTO copy FROM t"));
        assert!(!read_only("EXPLAIN ANALYZE DELETE FROM t"));
        assert!(!read_only(""));
    }

    #[test]
    fn tracks_transaction_statements() {
        assert_eq!(transaction_effect("BEGIN; UPDATE t SET a = 1 WHERE b", Engine::Postgres), Some(true));
        assert_eq!(transaction_effect("start transaction", Engine::MySql), Some(true));
        assert_eq!(transaction_effect("BEGIN; COMMIT;", Engine::Sqlite), Some(false));
        assert_eq!(transaction_effect("ROLLBACK TO SAVEPOINT s", Engine::Postgres), None);
        assert_eq!(transaction_effect("ROLLBACK", Engine::Postgres), Some(false));
        assert_eq!(transaction_effect("BEGIN; CREATE TABLE x (a int)", Engine::MySql), Some(false));
        assert_eq!(transaction_effect("BEGIN; CREATE TABLE x (a int)", Engine::Postgres), Some(true));
        assert_eq!(transaction_effect("SELECT 1", Engine::Postgres), None);
    }

    #[test]
    fn finds_and_binds_parameters() {
        let sql = "SELECT * FROM t WHERE a = :a AND b = ? AND c::text = :a AND d = $1 AND e = ?";
        assert_eq!(params(sql, Engine::MySql), [":a", "?1", "$1", "?2"]);
        assert_eq!(params("SELECT x ? 'k', $1", Engine::Postgres), ["$1"]);
        let values = [(":a", "it's"), ("?1", "42"), ("$1", "null"), ("?2", "1e3x")]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        assert_eq!(
            bind_params(sql, Engine::Sqlite, &values),
            "SELECT * FROM t WHERE a = 'it''s' AND b = 42 AND c::text = 'it''s' AND d = NULL AND e = '1e3x'"
        );
    }

    #[test]
    fn flags_risky_statements() {
        let found = risky("DELETE FROM a; DELETE FROM b WHERE id = 1; update c set x = 1; DROP TABLE d; SELECT 'drop'");
        assert_eq!(found.len(), 3);
        assert!(found[0].starts_with("DELETE FROM a") && found[2].starts_with("DROP TABLE d"));
        assert!(changes_schema("select 1; alter table x add y int") && !changes_schema("select 1"));
    }

    #[test]
    fn matches_brackets_and_finds_text() {
        let sql = "f(a, (b), ')') + 1";
        let tokens = tokenize(sql);
        assert_eq!(bracket_pair(sql, &tokens, 2), Some((1, 13)));
        assert_eq!(bracket_pair(sql, &tokens, 14), Some((13, 1)));
        assert_eq!(bracket_pair(sql, &tokens, 6), Some((5, 7)));
        assert_eq!(bracket_pair(sql, &tokens, 3), None);
        assert_eq!(find_all("Ab ab AB", "ab", false), [0..2, 3..5, 6..8]);
        assert_eq!(find_all("Ab ab AB", "ab", true), vec![3..5]);
    }
}
