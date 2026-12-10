//! Table structure tab: edit a table's columns (add, remove, reorder, change type,
//! nullability, defaults…) and see its keys, indexes and foreign keys.
//!
//! Edits stay local until saved. Saving (button or Ctrl+S) diffs the edited structure
//! against what was loaded and previews the ALTER statements before running them.

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{
        LdCircleAlert, LdGripVertical, LdKeyRound, LdLoaderCircle, LdPlay, LdPlus, LdRefreshCw,
        LdRotateCcw, LdSave, LdSquareTerminal, LdTable, LdTableProperties, LdX,
    },
    Icon,
};
use sqlx::postgres::PgConnection;

use crate::{
    app::AppState,
    querylog::LogEntry,
    db::{qualify, quote_ident, quote_mysql, Engine, Pool, TableRef, BROWSE_TIMEOUT},
    sql,
};

// ---------------------------------------------------------------------------
// Model
// ---------------------------------------------------------------------------

/// One column. Text fields hold SQL as typed; empty means "none".
#[derive(Clone, PartialEq, Debug, Default)]
pub struct ColumnDef {
    /// Stable while editing, so a renamed or moved column is still matched to the original.
    pub id: u64,
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    /// Default as an SQL expression, e.g. `'abc'`, `0` or `CURRENT_TIMESTAMP`.
    pub default: String,
    /// Generation expression of a computed column.
    pub computed: String,
    pub comment: String,
    // MySQL only.
    pub unsigned: bool,
    pub zerofill: bool,
    // Kept from the server so redefining a MySQL column doesn't silently drop them.
    pub auto_increment: bool,
    pub on_update: String,
    pub stored: bool,
    /// Set only when it differs from the table's collation.
    pub collation: String,
    /// Postgres identity column: "a" (GENERATED ALWAYS) or "d" (BY DEFAULT); empty otherwise.
    pub identity: String,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Index {
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ForeignKey {
    pub name: String,
    pub columns: Vec<String>,
    /// The referenced table as the sidebar shows it…
    pub ref_table: String,
    /// …and its Postgres schema and unqualified name, for opening it.
    pub ref_schema: Option<String>,
    pub ref_name: String,
    pub ref_columns: Vec<String>,
    pub on_update: String,
    pub on_delete: String,
}

impl ForeignKey {
    /// The referenced table, in `database`.
    pub fn target(&self, database: &str) -> TableRef {
        TableRef {
            database: database.into(),
            schema: self.ref_schema.clone(),
            name: self.ref_name.clone(),
            display: self.ref_table.clone(),
        }
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Structure {
    pub columns: Vec<ColumnDef>,
    pub primary_key: Vec<String>,
    pub indexes: Vec<Index>,
    pub uniques: Vec<Index>,
    pub foreign_keys: Vec<ForeignKey>,
    /// MySQL storage engine, e.g. InnoDB.
    pub engine: String,
    pub comment: String,
}

// ---------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------

/// name, type, nullable, default, extra, generation, comment, collation
type MySqlColumnRow = (String, String, String, Option<String>, String, Option<String>, String, Option<String>);
/// name, type, nullable, default, attgenerated, comment
type PgColumnRow = (String, String, bool, Option<String>, String, Option<String>, String);
/// name, columns, referenced table, referenced columns, on update, on delete
type PgForeignKeyRow = (String, String, Vec<String>, String, String, Vec<String>, String, String);

impl Pool {
    /// Columns, keys and indexes of `table`.
    pub async fn structure(&self, table: &TableRef) -> Result<Structure, String> {
        tokio::time::timeout(BROWSE_TIMEOUT, self.structure_inner(table))
            .await
            .map_err(|_| format!("Timed out after {}s", BROWSE_TIMEOUT.as_secs()))?
            .map_err(|e| e.to_string())
    }

    async fn structure_inner(&self, t: &TableRef) -> Result<Structure, sqlx::Error> {
        let mut s = Structure::default();
        match self {
            Self::MySql(p) => {
                let (engine, comment, collation): (Option<String>, Option<String>, Option<String>) = sqlx::query_as(
                    "SELECT CAST(ENGINE AS CHAR), CAST(TABLE_COMMENT AS CHAR), CAST(TABLE_COLLATION AS CHAR) \
                     FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
                )
                .bind(&t.database)
                .bind(&t.name)
                .fetch_one(p)
                .await?;
                s.engine = engine.unwrap_or_default();
                s.comment = comment.unwrap_or_default();

                let cols: Vec<MySqlColumnRow> = sqlx::query_as(
                    "SELECT CAST(COLUMN_NAME AS CHAR), CAST(COLUMN_TYPE AS CHAR), CAST(IS_NULLABLE AS CHAR), \
                     CAST(COLUMN_DEFAULT AS CHAR), CAST(EXTRA AS CHAR), CAST(GENERATION_EXPRESSION AS CHAR), \
                     CAST(COLUMN_COMMENT AS CHAR), CAST(COLLATION_NAME AS CHAR) \
                     FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
                     ORDER BY ORDINAL_POSITION",
                )
                .bind(&t.database)
                .bind(&t.name)
                .fetch_all(p)
                .await?;
                for (i, (name, column_type, nullable, default, extra, generation, comment, coll)) in
                    cols.into_iter().enumerate()
                {
                    let nullable = nullable == "YES";
                    let lower = extra.to_ascii_lowercase();
                    let words: Vec<&str> = column_type.split(' ').collect();
                    let computed = generation.unwrap_or_default();
                    s.columns.push(ColumnDef {
                        id: i as u64 + 1,
                        data_type: words.iter().filter(|w| !matches!(**w, "unsigned" | "zerofill")).copied().collect::<Vec<_>>().join(" "),
                        unsigned: words.contains(&"unsigned"),
                        zerofill: words.contains(&"zerofill"),
                        default: if computed.is_empty() { mysql_default(default, &extra, nullable) } else { String::new() },
                        stored: lower.contains("stored generated"),
                        computed,
                        auto_increment: lower.contains("auto_increment"),
                        on_update: lower.find("on update ").map(|at| extra[at + 10..].trim().to_string()).unwrap_or_default(),
                        collation: coll.filter(|c| Some(c) != collation.as_ref()).unwrap_or_default(),
                        name,
                        nullable,
                        comment,
                        identity: String::new(),
                    });
                }

                // Functional index parts have no column name.
                let parts: Vec<(String, i64, String)> = sqlx::query_as(
                    "SELECT CAST(INDEX_NAME AS CHAR), CAST(NON_UNIQUE AS SIGNED), \
                     CAST(COALESCE(COLUMN_NAME, '(expression)') AS CHAR) \
                     FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
                     ORDER BY INDEX_NAME = 'PRIMARY' DESC, INDEX_NAME, SEQ_IN_INDEX",
                )
                .bind(&t.database)
                .bind(&t.name)
                .fetch_all(p)
                .await?;
                for (name, non_unique, column) in parts {
                    if name == "PRIMARY" {
                        s.primary_key.push(column);
                        continue;
                    }
                    let list = if non_unique == 0 { &mut s.uniques } else { &mut s.indexes };
                    match list.last_mut().filter(|ix| ix.name == name) {
                        Some(ix) => ix.columns.push(column),
                        None => list.push(Index { name, columns: vec![column], unique: non_unique == 0 }),
                    }
                }

                let fks: Vec<(String, String, String, String, String, String)> = sqlx::query_as(
                    "SELECT CAST(k.CONSTRAINT_NAME AS CHAR), CAST(k.COLUMN_NAME AS CHAR), \
                     CAST(k.REFERENCED_TABLE_NAME AS CHAR), CAST(k.REFERENCED_COLUMN_NAME AS CHAR), \
                     CAST(r.UPDATE_RULE AS CHAR), CAST(r.DELETE_RULE AS CHAR) \
                     FROM information_schema.KEY_COLUMN_USAGE k \
                     JOIN information_schema.REFERENTIAL_CONSTRAINTS r \
                       ON r.CONSTRAINT_SCHEMA = k.CONSTRAINT_SCHEMA AND r.CONSTRAINT_NAME = k.CONSTRAINT_NAME \
                       AND r.TABLE_NAME = k.TABLE_NAME \
                     WHERE k.TABLE_SCHEMA = ? AND k.TABLE_NAME = ? AND k.REFERENCED_TABLE_NAME IS NOT NULL \
                     ORDER BY k.CONSTRAINT_NAME, k.ORDINAL_POSITION",
                )
                .bind(&t.database)
                .bind(&t.name)
                .fetch_all(p)
                .await?;
                for (name, column, ref_table, ref_column, on_update, on_delete) in fks {
                    match s.foreign_keys.last_mut().filter(|fk| fk.name == name) {
                        Some(fk) => {
                            fk.columns.push(column);
                            fk.ref_columns.push(ref_column);
                        }
                        None => s.foreign_keys.push(ForeignKey {
                            name,
                            columns: vec![column],
                            ref_name: ref_table.clone(),
                            ref_schema: None,
                            ref_table,
                            ref_columns: vec![ref_column],
                            on_update,
                            on_delete,
                        }),
                    }
                }
            }

            Self::Postgres(p) => {
                // Like objects(), a Postgres database needs its own connection.
                let mut conn = p.conn(&t.database).await?;
                let result = pg_structure(&mut conn, &pg_relation(t), &mut s).await;
                let _ = conn.close().await;
                result?;
            }

            Self::Sqlite(p) => {
                let cols: Vec<(String, String, bool, Option<String>, i64)> = sqlx::query_as(
                    "SELECT name, type, \"notnull\", dflt_value, pk FROM pragma_table_xinfo(?1, ?2) \
                     WHERE hidden = 0 ORDER BY cid",
                )
                .bind(&t.name)
                .bind(&t.database)
                .fetch_all(p)
                .await?;
                let mut pk: Vec<(i64, String)> = Vec::new();
                for (i, (name, data_type, not_null, default, pk_seq)) in cols.into_iter().enumerate() {
                    if pk_seq > 0 {
                        pk.push((pk_seq, name.clone()));
                    }
                    s.columns.push(ColumnDef {
                        id: i as u64 + 1,
                        name,
                        data_type,
                        nullable: !not_null,
                        default: default.unwrap_or_default(),
                        ..Default::default()
                    });
                }
                pk.sort();
                s.primary_key = pk.into_iter().map(|(_, name)| name).collect();

                let indexes: Vec<(String, bool, String)> =
                    sqlx::query_as("SELECT name, \"unique\", origin FROM pragma_index_list(?1, ?2) ORDER BY name")
                        .bind(&t.name)
                        .bind(&t.database)
                        .fetch_all(p)
                        .await?;
                for (name, unique, origin) in indexes {
                    if origin == "pk" {
                        continue;
                    }
                    let columns: Vec<Option<String>> =
                        sqlx::query_scalar("SELECT name FROM pragma_index_info(?1, ?2) ORDER BY seqno")
                            .bind(&name)
                            .bind(&t.database)
                            .fetch_all(p)
                            .await?;
                    let columns = columns.into_iter().map(|c| c.unwrap_or_else(|| "(expression)".into())).collect();
                    let ix = Index { name, columns, unique };
                    if origin == "u" { s.uniques.push(ix) } else { s.indexes.push(ix) }
                }

                let fks: Vec<(i64, String, String, Option<String>, String, String)> = sqlx::query_as(
                    "SELECT id, \"table\", \"from\", \"to\", on_update, on_delete \
                     FROM pragma_foreign_key_list(?1, ?2) ORDER BY id, seq",
                )
                .bind(&t.name)
                .bind(&t.database)
                .fetch_all(p)
                .await?;
                let mut last_id = -1;
                for (id, ref_table, column, ref_column, on_update, on_delete) in fks {
                    // `to` is NULL when the key references the other table's primary key.
                    let pos = if id == last_id { s.foreign_keys.last().map_or(0, |fk| fk.columns.len()) } else { 0 };
                    let ref_column = match ref_column {
                        Some(c) => c,
                        None => {
                            let pk: Vec<(String,)> = sqlx::query_as(
                                "SELECT name FROM pragma_table_info(?1, ?2) WHERE pk > 0 ORDER BY pk",
                            )
                            .bind(&ref_table)
                            .bind(&t.database)
                            .fetch_all(p)
                            .await?;
                            pk.into_iter().nth(pos).map_or_else(|| "(primary key)".into(), |(c,)| c)
                        }
                    };
                    if id == last_id {
                        let fk = s.foreign_keys.last_mut().expect("pushed for this id");
                        fk.columns.push(column);
                        fk.ref_columns.push(ref_column);
                    } else {
                        last_id = id;
                        s.foreign_keys.push(ForeignKey {
                            name: format!("fk_{id}"),
                            columns: vec![column],
                            ref_name: ref_table.clone(),
                            ref_schema: None,
                            ref_table,
                            ref_columns: vec![ref_column],
                            on_update,
                            on_delete,
                        });
                    }
                }
            }
        }
        Ok(s)
    }
}

/// name, schema, table, columns, referenced columns
type PgReferenceRow = (String, String, String, Vec<String>, Vec<String>);

/// A foreign key in another table (or this one) that points at a table: rows of `table`
/// whose `columns` equal a row's `ref_columns` refer to that row.
#[derive(Clone, PartialEq, Debug)]
pub struct Reference {
    pub name: String,
    pub table: TableRef,
    pub columns: Vec<String>,
    pub ref_columns: Vec<String>,
}

impl Pool {
    /// Foreign keys that reference `table`, by referencing table.
    pub async fn referencing(&self, table: &TableRef) -> Result<Vec<Reference>, String> {
        tokio::time::timeout(BROWSE_TIMEOUT, self.referencing_inner(table))
            .await
            .map_err(|_| format!("Timed out after {}s", BROWSE_TIMEOUT.as_secs()))?
            .map_err(|e| e.to_string())
    }

    async fn referencing_inner(&self, t: &TableRef) -> Result<Vec<Reference>, sqlx::Error> {
        let mut out: Vec<Reference> = Vec::new();
        // Rows come one per key column, grouped by key and in column order.
        fn push(out: &mut Vec<Reference>, name: String, table: TableRef, column: String, ref_column: String) {
            match out.last_mut().filter(|r| r.name == name && r.table == table) {
                Some(r) => {
                    r.columns.push(column);
                    r.ref_columns.push(ref_column);
                }
                None => out.push(Reference { name, table, columns: vec![column], ref_columns: vec![ref_column] }),
            }
        }
        match self {
            Self::Postgres(p) => {
                let mut conn = p.conn(&t.database).await?;
                let rows: Result<Vec<PgReferenceRow>, _> = sqlx::query_as(
                    "SELECT c.conname::text, n.nspname::text, r.relname::text, \
                     ARRAY(SELECT a.attname::text FROM unnest(c.conkey) WITH ORDINALITY k(n, o) \
                           JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = k.n ORDER BY k.o), \
                     ARRAY(SELECT a.attname::text FROM unnest(c.confkey) WITH ORDINALITY k(n, o) \
                           JOIN pg_attribute a ON a.attrelid = c.confrelid AND a.attnum = k.n ORDER BY k.o) \
                     FROM pg_constraint c JOIN pg_class r ON r.oid = c.conrelid \
                     JOIN pg_namespace n ON n.oid = r.relnamespace \
                     WHERE c.contype = 'f' AND c.confrelid = $1::regclass ORDER BY n.nspname, r.relname, c.conname",
                )
                .bind(pg_relation(t))
                .fetch_all(&mut *conn)
                .await;
                let _ = conn.close().await;
                for (name, schema, table, columns, ref_columns) in rows? {
                    let display = qualify(&schema, table.clone());
                    out.push(Reference {
                        name,
                        table: TableRef { database: t.database.clone(), schema: Some(schema), name: table, display },
                        columns,
                        ref_columns,
                    });
                }
            }
            Self::MySql(p) => {
                let rows: Vec<(String, String, String, String)> = sqlx::query_as(
                    "SELECT CAST(CONSTRAINT_NAME AS CHAR), CAST(TABLE_NAME AS CHAR), CAST(COLUMN_NAME AS CHAR), \
                     CAST(REFERENCED_COLUMN_NAME AS CHAR) FROM information_schema.KEY_COLUMN_USAGE \
                     WHERE TABLE_SCHEMA = ? AND REFERENCED_TABLE_SCHEMA = ? AND REFERENCED_TABLE_NAME = ? \
                     ORDER BY TABLE_NAME, CONSTRAINT_NAME, ORDINAL_POSITION",
                )
                .bind(&t.database)
                .bind(&t.database)
                .bind(&t.name)
                .fetch_all(p)
                .await?;
                for (name, table, column, ref_column) in rows {
                    let r = TableRef { database: t.database.clone(), schema: None, name: table.clone(), display: table };
                    push(&mut out, name, r, column, ref_column);
                }
            }
            Self::Sqlite(p) => {
                let rows: Vec<(String, i64, String, Option<String>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                    "SELECT m.name, f.id, f.\"from\", f.\"to\" FROM {}.sqlite_master m \
                     JOIN pragma_foreign_key_list(m.name, ?1) f \
                     WHERE m.type = 'table' AND f.\"table\" = ?2 COLLATE NOCASE ORDER BY m.name, f.id, f.seq",
                    quote_ident(&t.database)
                )))
                .bind(&t.database)
                .bind(&t.name)
                .fetch_all(p)
                .await?;
                // `to` is NULL when the key references the primary key.
                let pk: Vec<(String,)> =
                    sqlx::query_as("SELECT name FROM pragma_table_info(?1, ?2) WHERE pk > 0 ORDER BY pk")
                        .bind(&t.name)
                        .bind(&t.database)
                        .fetch_all(p)
                        .await?;
                for (table, id, column, ref_column) in rows {
                    let r = TableRef { database: t.database.clone(), schema: None, name: table.clone(), display: table };
                    let name = format!("fk_{id}");
                    let at = out.last().filter(|x| x.name == name && x.table == r).map_or(0, |x| x.columns.len());
                    let ref_column = ref_column.or_else(|| pk.get(at).map(|(c,)| c.clone())).unwrap_or_default();
                    push(&mut out, name, r, column, ref_column);
                }
            }
        }
        Ok(out)
    }
}

async fn pg_structure(conn: &mut PgConnection, relation: &str, s: &mut Structure) -> Result<(), sqlx::Error> {
    s.comment = sqlx::query_scalar::<_, Option<String>>("SELECT obj_description($1::regclass, 'pg_class')")
        .bind(relation)
        .fetch_one(&mut *conn)
        .await?
        .unwrap_or_default();

    let cols: Vec<PgColumnRow> = sqlx::query_as(
        "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), NOT a.attnotnull, \
         pg_get_expr(d.adbin, d.adrelid), a.attgenerated::text, col_description(a.attrelid, a.attnum), \
         a.attidentity::text \
         FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
         WHERE a.attrelid = $1::regclass AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
    )
    .bind(relation)
    .fetch_all(&mut *conn)
    .await?;
    for (i, (name, data_type, nullable, default, generated, comment, identity)) in cols.into_iter().enumerate() {
        // For a generated column the stored expression is its generation expression.
        let (default, computed) = match generated.as_str() {
            "s" => (String::new(), default.unwrap_or_default()),
            _ => (default.unwrap_or_default(), String::new()),
        };
        s.columns.push(ColumnDef {
            id: i as u64 + 1,
            name,
            data_type,
            nullable,
            default,
            stored: !computed.is_empty(),
            computed,
            comment: comment.unwrap_or_default(),
            identity: identity.trim().to_string(),
            ..Default::default()
        });
    }

    let constraints: Vec<PgForeignKeyRow> = sqlx::query_as(
        "SELECT c.conname::text, c.contype::text, \
         ARRAY(SELECT a.attname::text FROM unnest(c.conkey) WITH ORDINALITY k(n, o) \
               JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = k.n ORDER BY k.o), \
         COALESCE((SELECT n.nspname::text FROM pg_class r JOIN pg_namespace n ON n.oid = r.relnamespace \
                   WHERE r.oid = c.confrelid), ''), \
         COALESCE((SELECT r.relname::text FROM pg_class r WHERE r.oid = c.confrelid), ''), \
         ARRAY(SELECT a.attname::text FROM unnest(c.confkey) WITH ORDINALITY k(n, o) \
               JOIN pg_attribute a ON a.attrelid = c.confrelid AND a.attnum = k.n ORDER BY k.o), \
         c.confupdtype::text, c.confdeltype::text \
         FROM pg_constraint c WHERE c.conrelid = $1::regclass AND c.contype IN ('p', 'u', 'f') \
         ORDER BY c.conname",
    )
    .bind(relation)
    .fetch_all(&mut *conn)
    .await?;
    for (name, kind, columns, ref_schema, ref_name, ref_columns, on_update, on_delete) in constraints {
        match kind.as_str() {
            "p" => s.primary_key = columns,
            "u" => s.uniques.push(Index { name, columns, unique: true }),
            _ => s.foreign_keys.push(ForeignKey {
                name,
                columns,
                ref_table: qualify(&ref_schema, ref_name.clone()),
                ref_schema: Some(ref_schema),
                ref_name,
                ref_columns,
                on_update: pg_rule(&on_update).into(),
                on_delete: pg_rule(&on_delete).into(),
            }),
        }
    }

    // Indexes not backing a constraint (those are listed above).
    let indexes: Vec<(String, bool, Vec<String>)> = sqlx::query_as(
        "SELECT i.relname::text, x.indisunique, \
         ARRAY(SELECT pg_get_indexdef(x.indexrelid, k, true) FROM generate_series(1, x.indnkeyatts) k ORDER BY k) \
         FROM pg_index x JOIN pg_class i ON i.oid = x.indexrelid \
         WHERE x.indrelid = $1::regclass \
         AND NOT EXISTS (SELECT 1 FROM pg_constraint c WHERE c.conindid = x.indexrelid AND c.conrelid = x.indrelid AND c.contype IN ('p', 'u', 'x')) \
         ORDER BY i.relname",
    )
    .bind(relation)
    .fetch_all(&mut *conn)
    .await?;
    s.indexes = indexes.into_iter().map(|(name, unique, columns)| Index { name, columns, unique }).collect();
    Ok(())
}

fn pg_rule(code: &str) -> &'static str {
    match code {
        "r" => "RESTRICT",
        "c" => "CASCADE",
        "n" => "SET NULL",
        "d" => "SET DEFAULT",
        _ => "NO ACTION",
    }
}

/// MySQL reports defaults as bare values; turn one back into SQL.
fn mysql_default(value: Option<String>, extra: &str, nullable: bool) -> String {
    let Some(v) = value else { return String::new() };
    let lower = v.to_ascii_lowercase();
    if extra.contains("DEFAULT_GENERATED") {
        // CURRENT_TIMESTAMP may stand bare; other expressions need parentheses.
        return if lower.starts_with("current_timestamp") || v.starts_with('(') { v } else { format!("({v})") };
    }
    // MariaDB already reports SQL: quoted strings, `NULL` for none, current_timestamp().
    // shortcut: a MySQL string default that is literally NULL on a nullable column is lost.
    if v.starts_with('\'') || lower.starts_with("current_timestamp") || v.starts_with("b'") {
        return v;
    }
    if v == "NULL" && nullable {
        return String::new();
    }
    if v.parse::<f64>().is_ok() {
        return v;
    }
    string_literal(&v, Engine::MySql)
}

// ---------------------------------------------------------------------------
// ALTER statements
// ---------------------------------------------------------------------------

pub(crate) fn q(name: &str, engine: Engine) -> String {
    match engine {
        Engine::MySql => quote_mysql(name),
        _ => quote_ident(name),
    }
}

pub(crate) fn string_literal(value: &str, engine: Engine) -> String {
    match engine {
        // MySQL treats backslash as an escape inside strings by default.
        Engine::MySql => format!("'{}'", value.replace('\\', "\\\\").replace('\'', "''")),
        _ => format!("'{}'", value.replace('\'', "''")),
    }
}

pub(crate) fn pg_relation(t: &TableRef) -> String {
    match &t.schema {
        Some(schema) => format!("{}.{}", quote_ident(schema), quote_ident(&t.name)),
        None => quote_ident(&t.name),
    }
}

/// The table as named in ALTER statements.
pub(crate) fn relation(t: &TableRef, engine: Engine) -> String {
    match engine {
        // Runs in the tab's database (see Pool::run).
        Engine::MySql => quote_mysql(&t.name),
        Engine::Postgres => pg_relation(t),
        Engine::Sqlite if t.database != "main" => format!("{}.{}", quote_ident(&t.database), quote_ident(&t.name)),
        // Redis and MongoDB never get here (no SQL pool).
        Engine::Sqlite | Engine::Redis | Engine::Mongo => quote_ident(&t.name),
    }
}

/// Full column definition, as used by ADD COLUMN (and MySQL's MODIFY/CHANGE).
pub(crate) fn column_sql(c: &ColumnDef, engine: Engine) -> String {
    let mut out = format!("{} {}", q(c.name.trim(), engine), c.data_type.trim());
    if engine == Engine::MySql {
        if c.unsigned {
            out += " UNSIGNED";
        }
        if c.zerofill {
            out += " ZEROFILL";
        }
        if !c.collation.is_empty() {
            out += &format!(" COLLATE {}", c.collation);
        }
    }
    let computed = c.computed.trim();
    if !computed.is_empty() {
        out += &format!(" GENERATED ALWAYS AS ({computed})");
        match engine {
            // Postgres (before 18) only has stored generated columns.
            Engine::Postgres => out += " STORED",
            _ if c.stored => out += " STORED",
            _ => {}
        }
    }
    match c.identity.as_str() {
        "a" => out += " GENERATED ALWAYS AS IDENTITY",
        "d" => out += " GENERATED BY DEFAULT AS IDENTITY",
        _ => {}
    }
    out += if c.nullable { " NULL" } else { " NOT NULL" };
    if computed.is_empty() && c.identity.is_empty() && !c.default.trim().is_empty() {
        out += &format!(" DEFAULT {}", c.default.trim());
    }
    if engine == Engine::MySql {
        if !c.on_update.is_empty() {
            out += &format!(" ON UPDATE {}", c.on_update);
        }
        if c.auto_increment {
            out += " AUTO_INCREMENT";
        }
        if !c.comment.is_empty() {
            out += &format!(" COMMENT {}", string_literal(&c.comment, engine));
        }
    }
    out
}

/// Statements turning `old` into `new`, or why that can't be done.
pub fn alter_sql(engine: Engine, table: &TableRef, old: &Structure, new: &Structure) -> Result<Vec<String>, String> {
    let mut seen = std::collections::HashSet::new();
    for c in &new.columns {
        let name = c.name.trim();
        if name.is_empty() {
            return Err("Every column needs a name".into());
        }
        if c.data_type.trim().is_empty() {
            return Err(format!("Column \"{name}\" needs a data type"));
        }
        // Postgres names are case-sensitive; MySQL's and SQLite's column names aren't.
        let key = if engine == Engine::Postgres { name.to_string() } else { name.to_lowercase() };
        if !seen.insert(key) {
            return Err(format!("There are two columns named \"{name}\""));
        }
    }

    let t = relation(table, engine);
    let alter = |clause: String| format!("ALTER TABLE {t} {clause};");
    let find_old = |id: u64| old.columns.iter().find(|c| c.id == id);
    let mut out = Vec::new();

    for c in old.columns.iter().filter(|c| !new.columns.iter().any(|n| n.id == c.id)) {
        out.push(alter(format!("DROP COLUMN {}", q(&c.name, engine))));
    }

    if engine != Engine::MySql {
        // Only MySQL can place a column; elsewhere existing columns keep their order
        // and new ones are appended.
        let kept: Vec<u64> = old.columns.iter().map(|c| c.id).filter(|id| new.columns.iter().any(|n| n.id == *id)).collect();
        let mut expected = kept.clone();
        expected.extend(new.columns.iter().map(|c| c.id).filter(|id| !kept.contains(id)));
        if new.columns.iter().map(|c| c.id).ne(expected) {
            return Err(format!(
                "{} can't reorder columns: keep existing columns in their order, and new ones at the end",
                engine.label()
            ));
        }
    }

    match engine {
        Engine::MySql => {
            // Applied one statement at a time, so track the order the table has so far.
            let mut current: Vec<u64> = old.columns.iter().map(|c| c.id).filter(|id| new.columns.iter().any(|n| n.id == *id)).collect();
            for (i, c) in new.columns.iter().enumerate() {
                let prev = i.checked_sub(1).map(|j| &new.columns[j]);
                let place = match prev {
                    None => " FIRST".to_string(),
                    Some(p) => format!(" AFTER {}", q(p.name.trim(), engine)),
                };
                let Some(o) = find_old(c.id) else {
                    out.push(alter(format!("ADD COLUMN {}{place}", column_sql(c, engine))));
                    current.insert(i, c.id);
                    continue;
                };
                let at = current.iter().position(|id| *id == c.id).expect("kept columns are tracked");
                let moved = at.checked_sub(1).map(|j| current[j]) != prev.map(|p| p.id);
                if moved {
                    current.remove(at);
                    current.insert(i, c.id);
                }
                if !moved && o == c {
                    continue;
                }
                let place = if moved { place } else { String::new() };
                if o.name == c.name.trim() {
                    out.push(alter(format!("MODIFY COLUMN {}{place}", column_sql(c, engine))));
                } else {
                    // shortcut: swapping two names in one save fails (the second name is taken).
                    out.push(alter(format!("CHANGE COLUMN {} {}{place}", q(&o.name, engine), column_sql(c, engine))));
                }
            }
            if new.engine.trim() != old.engine {
                let e = new.engine.trim();
                if !e.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_') || e.is_empty() {
                    return Err(format!("\"{e}\" is not a storage engine name"));
                }
                out.push(alter(format!("ENGINE = {e}")));
            }
            if new.comment != old.comment {
                out.push(alter(format!("COMMENT = {}", string_literal(&new.comment, engine))));
            }
        }

        Engine::Postgres => {
            for c in &new.columns {
                let name = q(c.name.trim(), engine);
                let Some(o) = find_old(c.id) else {
                    out.push(alter(format!("ADD COLUMN {}", column_sql(c, engine))));
                    if !c.comment.is_empty() {
                        out.push(format!("COMMENT ON COLUMN {t}.{name} IS {};", string_literal(&c.comment, engine)));
                    }
                    continue;
                };
                if o.name != c.name.trim() {
                    out.push(alter(format!("RENAME COLUMN {} TO {name}", q(&o.name, engine))));
                }
                if o.data_type != c.data_type.trim() {
                    out.push(alter(format!("ALTER COLUMN {name} TYPE {}", c.data_type.trim())));
                }
                if o.nullable != c.nullable {
                    let change = if c.nullable { "DROP NOT NULL" } else { "SET NOT NULL" };
                    out.push(alter(format!("ALTER COLUMN {name} {change}")));
                }
                let (old_expr, new_expr) = (o.computed.trim(), c.computed.trim());
                if old_expr != new_expr {
                    match (old_expr.is_empty(), new_expr.is_empty()) {
                        (_, true) => out.push(alter(format!("ALTER COLUMN {name} DROP EXPRESSION"))),
                        (false, false) => out.push(alter(format!("ALTER COLUMN {name} SET EXPRESSION AS ({new_expr})"))),
                        (true, false) => {
                            return Err(format!("PostgreSQL can't make the existing column \"{}\" computed", c.name.trim()))
                        }
                    }
                }
                if new_expr.is_empty() && o.default != c.default.trim() {
                    out.push(alter(match c.default.trim() {
                        "" => format!("ALTER COLUMN {name} DROP DEFAULT"),
                        d => format!("ALTER COLUMN {name} SET DEFAULT {d}"),
                    }));
                }
                if o.comment != c.comment {
                    let comment = if c.comment.is_empty() { "NULL".into() } else { string_literal(&c.comment, engine) };
                    out.push(format!("COMMENT ON COLUMN {t}.{name} IS {comment};"));
                }
            }
            if new.comment != old.comment {
                let comment = if new.comment.is_empty() { "NULL".into() } else { string_literal(&new.comment, engine) };
                out.push(format!("COMMENT ON TABLE {t} IS {comment};"));
            }
        }

        // Redis and MongoDB never get here (no SQL pool).
        Engine::Sqlite | Engine::Redis | Engine::Mongo => {
            for c in &new.columns {
                let Some(o) = find_old(c.id) else {
                    out.push(alter(format!("ADD COLUMN {}", column_sql(c, engine))));
                    continue;
                };
                let renamed = ColumnDef { name: o.name.clone(), ..c.clone() };
                if renamed != *o {
                    // shortcut: changes beyond renaming need the table rebuilt (create, copy, swap).
                    return Err(format!(
                        "SQLite can only rename existing columns; \"{}\" has other changes",
                        c.name.trim()
                    ));
                }
                if o.name != c.name.trim() {
                    out.push(alter(format!("RENAME COLUMN {} TO {}", q(&o.name, engine), q(c.name.trim(), engine))));
                }
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------

/// Types offered while typing a column's data type; any other type can be typed too.
fn type_suggestions(engine: Engine) -> &'static [&'static str] {
    match engine {
        Engine::MySql => &[
            "int", "bigint", "smallint", "tinyint", "tinyint(1)", "decimal(18,2)", "double", "float",
            "varchar(255)", "char(36)", "text", "mediumtext", "longtext", "json", "date", "datetime",
            "timestamp", "time", "blob", "binary(16)", "enum('a','b')",
        ],
        Engine::Postgres => &[
            "integer", "bigint", "smallint", "numeric(18,2)", "double precision", "real", "boolean",
            "character varying(255)", "text", "uuid", "jsonb", "json", "date", "timestamp without time zone",
            "timestamp with time zone", "time without time zone", "bytea", "interval",
        ],
        // Redis and MongoDB never get here (no SQL pool).
        Engine::Sqlite | Engine::Redis | Engine::Mongo => &["INTEGER", "REAL", "TEXT", "BLOB", "NUMERIC"],
    }
}

fn new_column_type(engine: Engine) -> &'static str {
    match engine {
        Engine::MySql => "varchar(255)",
        Engine::Postgres => "text",
        // Redis and MongoDB never get here (no SQL pool).
        Engine::Sqlite | Engine::Redis | Engine::Mongo => "TEXT",
    }
}

/// What the save dialog shows.
#[derive(Clone, PartialEq)]
struct Preview {
    /// Statements to run, or why the changes can't be saved.
    sql: Result<String, String>,
    running: bool,
    error: Option<String>,
}

#[component]
pub fn StructureView(id: u64, conn: u64, table: TableRef, visible: bool) -> Element {
    let state = use_context::<AppState>();
    let mut original = use_signal(|| None::<Structure>);
    let mut edited = use_signal(Structure::default);
    let mut load_error = use_signal(|| None::<String>);
    let mut loading = use_signal(|| true);
    let mut preview = use_signal(|| None::<Preview>);
    // Row being dragged by its handle, and the row it would land on.
    let mut drag = use_signal(|| None::<usize>);
    let mut over = use_signal(|| None::<usize>);
    let source = use_signal(|| table.clone());
    let engine = state.sessions.read().get(&conn).map(|s| s.config.engine).unwrap_or(Engine::MySql);
    let pool = move || state.sessions.peek().get(&conn).and_then(|s| s.sql());

    let mut load = move || {
        let Some(pool) = pool() else { return };
        loading.set(true);
        let table = source.peek().clone();
        spawn(async move {
            let result = pool.structure(&table).await;
            loading.set(false);
            match result {
                Ok(s) => {
                    load_error.set(None);
                    edited.set(s.clone());
                    original.set(Some(s));
                }
                Err(e) => load_error.set(Some(e)),
            }
        });
    };
    // Reads nothing reactive, so it runs once when the tab opens.
    use_effect(load);

    let dirty = original.read().as_ref().is_some_and(|o| *o != *edited.read());
    // Closing the tab with unsaved structure edits asks first.
    use_effect(move || state.set_dirty(id, original.read().as_ref().is_some_and(|o| *o != *edited.read())));
    let mut open_preview = move || {
        let Some(old) = original.peek().clone() else { return };
        if old == *edited.peek() {
            return;
        }
        let sql = alter_sql(engine, &source.peek(), &old, &edited.peek()).map(|s| s.join("\n"));
        preview.set(Some(Preview { sql, running: false, error: None }));
    };

    // Ctrl+S (sent by the app-wide shortcut script) saves the active structure tab.
    let mut seen = use_signal(|| *state.save_request.peek());
    use_effect(move || {
        let n = (state.save_request)();
        if n != *seen.peek() {
            seen.set(n);
            if *state.active_tab.peek() == Some(id) && !*state.form_open.peek() {
                open_preview();
            }
        }
    });

    let mut execute = move || {
        let Some(Preview { sql: Ok(sql), .. }) = preview.peek().clone() else { return };
        let Some(pool) = pool() else { return };
        let database = source.peek().database.clone();
        preview.with_mut(|p| {
            if let Some(p) = p {
                p.running = true;
                p.error = None;
            }
        });
        spawn(async move {
            let started = std::time::Instant::now();
            let result = pool.run(&database, &sql).await;
            let entry = LogEntry {
                database,
                source: "Structure".into(),
                sql,
                millis: started.elapsed().as_millis() as u64,
                affected: result.as_ref().ok().map(|o| o.affected),
                error: result.as_ref().err().cloned(),
                ..Default::default()
            };
            state.log_query(conn, entry);
            match result {
                Ok(_) => {
                    preview.set(None);
                    load();
                }
                Err(e) => preview.with_mut(|p| {
                    if let Some(p) = p {
                        p.running = false;
                        p.error = Some(e);
                    }
                }),
            }
        });
    };

    let mut add_column = move || {
        let mut s = edited.write();
        let next = s.columns.iter().map(|c| c.id).chain(original.peek().iter().flat_map(|o| o.columns.iter().map(|c| c.id))).max().unwrap_or(0) + 1;
        s.columns.push(ColumnDef { id: next, data_type: new_column_type(engine).into(), nullable: true, ..Default::default() });
    };

    let mut move_column = move |from: usize, to: usize| {
        let mut s = edited.write();
        if from < s.columns.len() && to < s.columns.len() && from != to {
            let c = s.columns.remove(from);
            s.columns.insert(to, c);
        }
    };

    let conn_name = state.sessions.read().get(&conn).map(|s| s.config.display_name()).unwrap_or_default();
    let mysql = engine == Engine::MySql;
    let has_comment = engine != Engine::Sqlite;
    let types_id = format!("types-{id}");
    let old_columns = original.read().as_ref().map(|o| o.columns.clone()).unwrap_or_default();
    let s = edited.read().clone();
    let removed = old_columns.iter().filter(|o| !s.columns.iter().any(|c| c.id == o.id)).count();

    rsx! {
        div {
            class: if drag().is_some() { "table-view structure-view dragging" } else { "table-view structure-view" },
            hidden: !visible,
            onmouseup: move |_| {
                if let (Some(from), Some(to)) = (drag(), over()) {
                    move_column(from, to);
                }
                drag.set(None);
                over.set(None);
            },
            onmouseleave: move |_| {
                drag.set(None);
                over.set(None);
            },
            div { class: "table-head",
                span { class: "object-icon k-table",
                    Icon { icon: LdTableProperties }
                }
                div { class: "table-title",
                    h2 { "{table.display}" }
                    span { class: "muted", "{conn_name} / {table.database} · structure" }
                }
                span { class: "spacer" }
                if loading() {
                    span { class: "muted loading-note",
                        Icon { icon: LdLoaderCircle, class: "spin" }
                        "Loading…"
                    }
                }
                button {
                    class: "btn",
                    title: "Open this table's rows",
                    onclick: move |_| state.open_tab(conn, source.peek().clone(), false),
                    Icon { icon: LdTable }
                    "Data"
                }
                button {
                    class: "btn",
                    title: "Reload from the database (discards changes)",
                    onclick: move |_| load(),
                    Icon { icon: LdRefreshCw }
                }
                button {
                    class: "btn",
                    disabled: !dirty,
                    onclick: move |_| {
                        if let Some(o) = original.peek().clone() {
                            edited.set(o);
                        }
                    },
                    Icon { icon: LdRotateCcw }
                    "Reset changes"
                }
                button {
                    class: "btn btn-primary",
                    disabled: !dirty,
                    title: "Preview and apply the changes (Ctrl+S)",
                    onclick: move |_| open_preview(),
                    Icon { icon: LdSave }
                    "Save"
                }
            }
            if let Some(e) = load_error() {
                div { class: "alert err table-note",
                    Icon { icon: LdCircleAlert }
                    span { "{e}" }
                }
            }
            if original.read().is_some() {
                div { class: "struct-body",
                    if mysql || has_comment {
                        section { class: "struct-section",
                            h3 { class: "struct-head", "Table properties" }
                            div { class: "row",
                                if mysql {
                                    label { class: "field engine-field",
                                        span { class: "field-label", "Engine" }
                                        input {
                                            value: "{s.engine}",
                                            list: "engines-{id}",
                                            spellcheck: false,
                                            oninput: move |e| edited.write().engine = e.value(),
                                        }
                                        datalist { id: "engines-{id}",
                                            for e in ["InnoDB", "MyISAM", "MEMORY", "ARCHIVE", "Aria"] {
                                                option { value: e }
                                            }
                                        }
                                    }
                                }
                                label { class: "field grow",
                                    span { class: "field-label", "Comment" }
                                    input {
                                        value: "{s.comment}",
                                        oninput: move |e| edited.write().comment = e.value(),
                                    }
                                }
                            }
                        }
                    }

                    section { class: "struct-section",
                        h3 { class: "struct-head",
                            "Columns"
                            span { class: "count", "{s.columns.len()}" }
                            if removed > 0 {
                                span { class: "count removed", "{removed} removed" }
                            }
                            button {
                                class: "link-btn",
                                onclick: move |_| add_column(),
                                Icon { icon: LdPlus }
                                "Add column"
                            }
                        }
                        datalist { id: "{types_id}",
                            for t in type_suggestions(engine) {
                                option { value: *t }
                            }
                        }
                        div { class: "struct-scroll",
                            table { class: "grid struct-grid",
                                thead {
                                    tr {
                                        th { class: "handle-col" }
                                        th { "Name" }
                                        th { "Nullability" }
                                        th { "Data type" }
                                        th { "Default value" }
                                        th { "Computed expression" }
                                        if mysql {
                                            th { "Unsigned" }
                                            th { "Zero fill" }
                                        }
                                        if has_comment {
                                            th { "Comment" }
                                        }
                                        th {}
                                    }
                                }
                                tbody {
                                    for (i, c) in s.columns.iter().cloned().enumerate() {
                                        tr {
                                            key: "{c.id}",
                                            class: row_class(&c, &old_columns, drag(), over(), i),
                                            onmouseenter: move |_| {
                                                if drag().is_some() {
                                                    over.set(Some(i));
                                                }
                                            },
                                            td { class: "handle-col",
                                                button {
                                                    class: "icon-btn drag-handle",
                                                    title: "Drag to reorder (or focus and use ↑ ↓)",
                                                    onmousedown: move |e| {
                                                        e.prevent_default();
                                                        drag.set(Some(i));
                                                        over.set(Some(i));
                                                    },
                                                    onkeydown: move |e| match e.key() {
                                                        Key::ArrowUp if i > 0 => {
                                                            e.prevent_default();
                                                            move_column(i, i - 1);
                                                        }
                                                        Key::ArrowDown => {
                                                            e.prevent_default();
                                                            move_column(i, i + 1);
                                                        }
                                                        _ => {}
                                                    },
                                                    Icon { icon: LdGripVertical }
                                                }
                                            }
                                            td {
                                                div { class: "name-cell",
                                                    if s.primary_key.contains(&c.name) {
                                                        span {
                                                            class: "pk-mark",
                                                            title: "Primary key",
                                                            Icon { icon: LdKeyRound }
                                                        }
                                                    }
                                                    input {
                                                        value: "{c.name}",
                                                        placeholder: "name",
                                                        spellcheck: false,
                                                        autocomplete: "off",
                                                        onmounted: move |e| async move {
                                                            // Focus the name of a just-added column.
                                                            if edited.peek().columns.get(i).is_some_and(|c| c.name.is_empty()) {
                                                                let _ = e.set_focus(true).await;
                                                            }
                                                        },
                                                        oninput: move |e| edited.write().columns[i].name = e.value(),
                                                    }
                                                    if c.auto_increment {
                                                        span {
                                                            class: "tag",
                                                            title: "AUTO_INCREMENT",
                                                            "auto"
                                                        }
                                                    }
                                                }
                                            }
                                            td {
                                                select { onchange: move |e| edited.write().columns[i].nullable = e.value() == "null",
                                                    option {
                                                        value: "null",
                                                        selected: c.nullable,
                                                        "NULL"
                                                    }
                                                    option {
                                                        value: "not",
                                                        selected: !c.nullable,
                                                        "NOT NULL"
                                                    }
                                                }
                                            }
                                            td {
                                                input {
                                                    value: "{c.data_type}",
                                                    list: "{types_id}",
                                                    spellcheck: false,
                                                    autocomplete: "off",
                                                    oninput: move |e| edited.write().columns[i].data_type = e.value(),
                                                }
                                            }
                                            td {
                                                input {
                                                    value: "{c.default}",
                                                    placeholder: if c.computed.is_empty() { "none" } else { "" },
                                                    title: "An SQL expression: quote text, e.g. 'abc'",
                                                    disabled: !c.computed.is_empty(),
                                                    spellcheck: false,
                                                    oninput: move |e| edited.write().columns[i].default = e.value(),
                                                }
                                            }
                                            td {
                                                input {
                                                    value: "{c.computed}",
                                                    spellcheck: false,
                                                    oninput: move |e| edited.write().columns[i].computed = e.value(),
                                                }
                                            }
                                            if mysql {
                                                td { class: "check-col",
                                                    input {
                                                        r#type: "checkbox",
                                                        checked: c.unsigned,
                                                        onchange: move |e| edited.write().columns[i].unsigned = e.checked(),
                                                    }
                                                }
                                                td { class: "check-col",
                                                    input {
                                                        r#type: "checkbox",
                                                        checked: c.zerofill,
                                                        onchange: move |e| edited.write().columns[i].zerofill = e.checked(),
                                                    }
                                                }
                                            }
                                            if has_comment {
                                                td {
                                                    input {
                                                        value: "{c.comment}",
                                                        oninput: move |e| edited.write().columns[i].comment = e.value(),
                                                    }
                                                }
                                            }
                                            td {
                                                button {
                                                    class: "icon-btn danger",
                                                    title: "Remove column",
                                                    onclick: move |_| {
                                                        edited.write().columns.remove(i);
                                                    },
                                                    Icon { icon: LdX }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    KeyList {
                        title: "Primary key",
                        empty: "No primary key",
                        rows: if s.primary_key.is_empty() { vec![] } else { vec![vec![s.primary_key.join(", ")]] },
                        headers: vec!["Columns".to_string()],
                    }
                    KeyList {
                        title: "Indexes",
                        empty: "No indexes",
                        headers: vec!["Name".into(), "Columns".into(), "Unique".into()],
                        rows: s.indexes
                            .iter()
                            .map(|ix| vec![ix.name.clone(), ix.columns.join(", "), yes_no(ix.unique)])
                            .collect::<Vec<_>>(),
                    }
                    KeyList {
                        title: "Unique constraints",
                        empty: "No unique constraints",
                        headers: vec!["Name".into(), "Columns".into()],
                        rows: s.uniques
                            .iter()
                            .map(|ix| vec![ix.name.clone(), ix.columns.join(", ")])
                            .collect::<Vec<_>>(),
                    }
                    KeyList {
                        title: "Foreign keys",
                        empty: "No foreign keys",
                        headers: vec![
                            "Name".into(),
                            "Columns".into(),
                            "References".into(),
                            "On update".into(),
                            "On delete".into(),
                        ],
                        rows: s
                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    .foreign_keys
                            .iter()
                            .map(|fk| {
                                vec![
                                    fk.name.clone(),
                                    fk.columns.join(", "),
                                    format!("{} ({})", fk.ref_table, fk.ref_columns.join(", ")),
                                    fk.on_update.clone(),
                                    fk.on_delete.clone(),
                                ]
                            })
                            .collect::<Vec<_>>(),
                    }
                }
            } else if loading() {
                div { class: "table-note",
                    Icon { icon: LdLoaderCircle, class: "spin" }
                    "Loading structure…"
                }
            }

            if let Some(p) = preview() {
                div {
                    class: "modal-backdrop",
                    onclick: move |_| {
                        if !p.running {
                            preview.set(None);
                        }
                    },
                }
                div {
                    class: "modal",
                    role: "dialog",
                    aria_label: "Save changes",
                    tabindex: -1,
                    onmounted: move |e| async move {
                        let _ = e.set_focus(true).await;
                    },
                    // Enter applies; on a focused button it presses that button instead.
                    onkeydown: move |e| {
                        let (running, ready) = preview
                            .peek()
                            .as_ref()
                            .map_or((false, false), |p| (p.running, p.sql.is_ok()));
                        match e.key() {
                            Key::Escape if !running => preview.set(None),
                            Key::Enter if !running && ready => {
                                e.prevent_default();
                                execute();
                            }
                            _ => {}
                        }
                    },
                    div {
                        class: "guide-head",
                        onkeydown: |e| e.stop_propagation(),
                        span { class: "modal-title", "Save changes" }
                        button {
                            class: "icon-btn",
                            title: "Close",
                            disabled: p.running,
                            onclick: move |_| preview.set(None),
                            Icon { icon: LdX }
                        }
                    }
                    match &p.sql {
                        Ok(text) => rsx! {
                            pre { class: "sql-preview",
                                for t in sql::tokenize(text) {
                                    span { class: t.kind.class(), "{&text[t.start..t.end]}" }
                                }
                            }
                            if mysql {
                                p { class: "hint modal-hint",
                                    "MySQL commits each statement on its own: if one fails, the ones before it stay applied."
                                }
                            }
                        },
                        Err(e) => rsx! {
                            div { class: "alert err",
                                Icon { icon: LdCircleAlert }
                                span { "{e}" }
                            }
                        },
                    }
                    if let Some(e) = &p.error {
                        div { class: "alert err",
                            Icon { icon: LdCircleAlert }
                            span { class: "pre-wrap", "{e}" }
                        }
                    }
                    div { class: "actions", onkeydown: |e| e.stop_propagation(),
                        if let Ok(text) = p.sql.clone() {
                            button {
                                class: "btn",
                                disabled: p.running,
                                title: "Edit the statements in a query tab instead",
                                onclick: move |_| {
                                    preview.set(None);
                                    state.open_query(conn, source.peek().database.clone(), text.clone());
                                },
                                Icon { icon: LdSquareTerminal }
                                "Open in query tab"
                            }
                        }
                        span { class: "spacer" }
                        button {
                            class: "btn",
                            disabled: p.running,
                            onclick: move |_| preview.set(None),
                            "Cancel"
                        }
                        button {
                            class: "btn btn-primary",
                            disabled: p.running || p.sql.is_err(),
                            title: "Apply (Enter)",
                            onclick: move |_| execute(),
                            if p.running {
                                Icon { icon: LdLoaderCircle, class: "spin" }
                                "Applying…"
                            } else {
                                Icon { icon: LdPlay }
                                "Apply"
                            }
                        }
                    }
                }
            }
        }
    }
}

/// `new`, `changed`, or a drop marker while dragging.
fn row_class(c: &ColumnDef, old: &[ColumnDef], drag: Option<usize>, over: Option<usize>, i: usize) -> String {
    let mut class = match old.iter().find(|o| o.id == c.id) {
        None => "new".to_string(),
        Some(o) if o != c => "changed".to_string(),
        _ => String::new(),
    };
    match (drag, over) {
        (Some(from), _) if from == i => class += " dragging",
        (Some(from), Some(to)) if to == i => class += if to > from { " drop-after" } else { " drop-before" },
        _ => {}
    }
    class
}

fn yes_no(b: bool) -> String {
    if b { "YES" } else { "NO" }.into()
}

/// A read-only section listing keys or indexes.
#[component]
fn KeyList(title: String, empty: String, headers: Vec<String>, rows: Vec<Vec<String>>) -> Element {
    rsx! {
        section { class: "struct-section",
            h3 { class: "struct-head",
                "{title}"
                span { class: "count", "{rows.len()}" }
            }
            if rows.is_empty() {
                p { class: "empty", "{empty}" }
            } else {
                table { class: "grid struct-grid readonly",
                    thead {
                        tr {
                            for h in headers {
                                th { "{h}" }
                            }
                        }
                    }
                    tbody {
                        for row in rows {
                            tr {
                                for cell in row {
                                    td { title: "{cell}", "{cell}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(id: u64, name: &str, ty: &str) -> ColumnDef {
        ColumnDef { id, name: name.into(), data_type: ty.into(), nullable: true, ..Default::default() }
    }

    fn table(columns: Vec<ColumnDef>) -> Structure {
        Structure { columns, engine: "InnoDB".into(), ..Default::default() }
    }

    fn t() -> TableRef {
        TableRef { database: "main".into(), schema: None, name: "users".into(), display: "users".into() }
    }

    #[test]
    fn mysql_moves_renames_adds_and_drops() {
        let old = table(vec![col(1, "id", "int"), col(2, "a", "int"), col(3, "b", "int"), col(4, "gone", "int")]);
        let mut new = table(vec![col(1, "id", "int"), col(3, "b", "int"), col(2, "a2", "int"), col(5, "c", "text")]);
        new.columns[0].nullable = false;
        let sql = alter_sql(Engine::MySql, &t(), &old, &new).unwrap();
        assert_eq!(
            sql,
            [
                "ALTER TABLE `users` DROP COLUMN `gone`;",
                "ALTER TABLE `users` MODIFY COLUMN `id` int NOT NULL;",
                "ALTER TABLE `users` MODIFY COLUMN `b` int NULL AFTER `id`;",
                "ALTER TABLE `users` CHANGE COLUMN `a` `a2` int NULL;",
                "ALTER TABLE `users` ADD COLUMN `c` text NULL AFTER `a2`;",
            ]
        );
        assert_eq!(alter_sql(Engine::MySql, &t(), &old, &old).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn mysql_keeps_hidden_attributes() {
        let c = ColumnDef {
            unsigned: true,
            auto_increment: true,
            default: String::new(),
            comment: "it's".into(),
            nullable: false,
            ..col(1, "id", "int")
        };
        assert_eq!(column_sql(&c, Engine::MySql), "`id` int UNSIGNED NOT NULL AUTO_INCREMENT COMMENT 'it''s'");
        assert_eq!(mysql_default(Some("abc".into()), "", true), "'abc'");
        assert_eq!(mysql_default(Some("0".into()), "", false), "0");
        assert_eq!(mysql_default(Some("CURRENT_TIMESTAMP".into()), "DEFAULT_GENERATED", false), "CURRENT_TIMESTAMP");
        assert_eq!(mysql_default(Some("NULL".into()), "", true), "");
    }

    #[test]
    fn postgres_alters_in_place_but_never_reorders() {
        let old = table(vec![col(1, "id", "integer"), col(2, "name", "text")]);
        let mut new = table(vec![col(1, "id", "bigint"), col(2, "full_name", "text"), col(3, "age", "integer")]);
        new.columns[1].default = "'x'".into();
        new.columns[1].comment = "who".into();
        let sql = alter_sql(Engine::Postgres, &t(), &old, &new).unwrap();
        assert_eq!(
            sql,
            [
                "ALTER TABLE \"users\" ALTER COLUMN \"id\" TYPE bigint;",
                "ALTER TABLE \"users\" RENAME COLUMN \"name\" TO \"full_name\";",
                "ALTER TABLE \"users\" ALTER COLUMN \"full_name\" SET DEFAULT 'x';",
                "COMMENT ON COLUMN \"users\".\"full_name\" IS 'who';",
                "ALTER TABLE \"users\" ADD COLUMN \"age\" integer NULL;",
            ]
        );
        let swapped = table(vec![col(2, "name", "text"), col(1, "id", "integer")]);
        assert!(alter_sql(Engine::Postgres, &t(), &old, &swapped).unwrap_err().contains("reorder"));
    }

    #[test]
    fn rejects_invalid_columns() {
        let old = table(vec![col(1, "id", "int")]);
        let dup = table(vec![col(1, "id", "int"), col(2, "ID", "int")]);
        assert!(alter_sql(Engine::MySql, &t(), &old, &dup).unwrap_err().contains("two columns"));
        let unnamed = table(vec![col(1, "", "int")]);
        assert!(alter_sql(Engine::MySql, &t(), &old, &unnamed).is_err());
        let retyped = table(vec![col(1, "id", "TEXT")]);
        assert!(alter_sql(Engine::Sqlite, &t(), &old, &retyped).is_err());
    }

    #[tokio::test]
    async fn loads_and_alters_sqlite() {
        let opts: sqlx::sqlite::SqliteConnectOptions = "sqlite::memory:".parse().unwrap();
        let pool = Pool::Sqlite(sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect_with(opts).await.unwrap());
        pool.run(
            "main",
            "CREATE TABLE parent (id INTEGER PRIMARY KEY);
             CREATE TABLE child (id INTEGER PRIMARY KEY, parent_id INTEGER NOT NULL REFERENCES parent(id) ON DELETE CASCADE,
               email TEXT UNIQUE, note TEXT DEFAULT 'hi');
             CREATE INDEX child_note ON child(note);
             CREATE TABLE pet (owner INTEGER REFERENCES parent);",
        )
        .await
        .unwrap();
        let s = pool.structure(&TableRef { name: "child".into(), display: "child".into(), ..t() }).await.unwrap();
        assert_eq!(s.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["id", "parent_id", "email", "note"]);
        assert_eq!(s.columns[3].default, "'hi'");
        assert!(!s.columns[1].nullable);
        assert_eq!(s.primary_key, ["id"]);
        assert_eq!(s.indexes[0].columns, ["note"]);
        assert_eq!(s.uniques[0].columns, ["email"]);
        assert_eq!((s.foreign_keys[0].ref_table.as_str(), s.foreign_keys[0].on_delete.as_str()), ("parent", "CASCADE"));
        // A key naming only the table references its primary key.
        let pet = pool.structure(&TableRef { name: "pet".into(), display: "pet".into(), ..t() }).await.unwrap();
        assert_eq!((pet.foreign_keys[0].ref_name.as_str(), pet.foreign_keys[0].ref_columns.as_slice()), ("parent", ["id".to_string()].as_slice()));

        let mut new = s.clone();
        new.columns[3].name = "memo".into();
        new.columns.push(ColumnDef { id: 9, name: "age".into(), data_type: "INTEGER".into(), nullable: true, ..Default::default() });
        let table = TableRef { name: "child".into(), display: "child".into(), ..t() };
        let sql = alter_sql(Engine::Sqlite, &table, &s, &new).unwrap().join("\n");
        pool.run("main", &sql).await.unwrap();
        let after = pool.structure(&table).await.unwrap();
        assert_eq!(after.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["id", "parent_id", "email", "memo", "age"]);
    }
}
