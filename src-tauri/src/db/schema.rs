//! Whether a database has the tables it should have.
//!
//! The number of the schema in a file says what was meant to be in it. A file that
//! says so and has a table less would open, and fail later in some query.

use std::collections::BTreeSet;

use rusqlite::Connection;

/// Whether every table, column and index of `expected` is in `found` too.
///
/// Only the names are compared: the text of a definition may be written another way
/// by another version of SQLite.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub(super) fn has_all_of(found: &Connection, expected: &Connection) -> rusqlite::Result<bool> {
    Ok(names(expected)?.is_subset(&names(found)?))
}

/// Whether `found` has exactly the tables and indexes of `expected`, each with the same
/// columns in the same order: no trigger or view, which would do something when a table is
/// read or written, and no column that is made up when it is read.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub(super) fn is_the_same(found: &Connection, expected: &Connection) -> rusqlite::Result<bool> {
    Ok(objects(found)? == objects(expected)?)
}

/// What there is: its type, its name, the table it is of, and the columns of a table.
type Object = (String, String, String, Vec<Column>);
/// The name of a column, its type, whether it is never null, its place in the primary key,
/// and whether it is made up.
type Column = (String, String, bool, u32, u32);

fn objects(conn: &Connection) -> rusqlite::Result<BTreeSet<Object>> {
    let mut columns = conn.prepare(
        "SELECT name, type, \"notnull\", pk, hidden FROM pragma_table_xinfo(?1) ORDER BY cid",
    )?;
    conn.prepare("SELECT type, name, tbl_name FROM sqlite_schema")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .map(|object| {
            let (kind, name, table): (String, String, String) = object?;
            let columns = columns
                .query_map([&name], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok((kind, name, table, columns))
        })
        .collect()
}

fn names(conn: &Connection) -> rusqlite::Result<BTreeSet<(String, String)>> {
    conn.prepare(
        "SELECT m.name, c.name FROM sqlite_schema m JOIN pragma_table_info(m.name) c \
         WHERE m.type = 'table' \
         UNION ALL \
         SELECT tbl_name, name FROM sqlite_schema WHERE type = 'index' AND sql IS NOT NULL",
    )?
    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
    .collect()
}
