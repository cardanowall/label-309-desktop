//! The public side of the identities in the vault.
//!
//! The vault is the source; `identity_meta` repeats what the rest of the database
//! refers to and what is needed while the vault is locked.
//!
//! Dropping an identity here drops what was found for it in the public records. So
//! [`reconcile`] is only given the identities of an open vault, which are all there
//! are. What a file says while it is locked, or that there is none, is no reason to
//! drop anything.

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use super::models::IdentityMetaRow;
use super::now_secs;
use crate::vault::projection::IdentityProjection;

fn row_to_identity(row: &rusqlite::Row<'_>) -> rusqlite::Result<IdentityMetaRow> {
    Ok(IdentityMetaRow {
        id: row.get(0)?,
        ed25519_pub: row.get(1)?,
        x25519_pub: row.get(2)?,
        xwing_pub: row.get(3)?,
        fingerprint: row.get(4)?,
        age_recipient: row.get(5)?,
        age1pqc_recipient: row.get(6)?,
        archived: row.get(7)?,
        created_at: row.get(8)?,
    })
}

const SELECT_COLS: &str = "id, ed25519_pub, x25519_pub, xwing_pub, \
     fingerprint, age_recipient, age1pqc_recipient, archived, created_at";

/// Make the identities here exactly `projections`.
///
/// What was found for an identity that is gone goes with it, also when it was gone
/// before: the two are in different files, so one of them may have been replaced
/// since.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn reconcile(conn: &Connection, projections: &[IdentityProjection]) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    follow_seeds(&tx, projections)?;

    let keep: HashSet<&str> = projections.iter().map(|p| p.identity_id.as_str()).collect();
    let existing: Vec<String> = {
        let mut stmt = tx.prepare("SELECT id FROM identity_meta")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for id in existing.iter().filter(|id| !keep.contains(id.as_str())) {
        tx.execute("DELETE FROM identity_meta WHERE id = ?1", params![id])?;
    }
    write(&tx, projections)?;
    tx.commit()
}

/// Add `projections` to the identities here, or bring them up to date. For a vault of which
/// nobody knows whether it is the latest one: what it has not may be in the one that is.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn add(conn: &Connection, projections: &[IdentityProjection]) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    follow_seeds(&tx, projections)?;
    write(&tx, projections)?;
    tx.commit()
}

/// A seed that came in once more, or comes from another copy of the vault, has an id of its own
/// there. What is known of the identity goes over to that one.
fn follow_seeds(tx: &Transaction, projections: &[IdentityProjection]) -> rusqlite::Result<()> {
    for p in projections {
        let Some(before) = by_key(tx, &p.ed25519_pub)?.filter(|row| row.id != p.identity_id) else {
            continue;
        };
        // Until the end of this transaction, the publications may name an id that is not there.
        tx.execute_batch("PRAGMA defer_foreign_keys = ON")?;
        for change in [
            "UPDATE identity_meta SET id = ?2 WHERE id = ?1",
            "UPDATE sent SET identity_id = ?2 WHERE identity_id = ?1",
            "UPDATE OR REPLACE inbox_match SET identity_id = ?2 WHERE identity_id = ?1",
            "UPDATE OR REPLACE identity_scan SET identity_id = ?2 WHERE identity_id = ?1",
        ] {
            tx.execute(change, params![before.id, p.identity_id])?;
        }
    }
    Ok(())
}

fn write(conn: &Connection, projections: &[IdentityProjection]) -> rusqlite::Result<()> {
    for p in projections {
        conn.execute(
            "INSERT INTO identity_meta \
             (id, ed25519_pub, x25519_pub, xwing_pub, fingerprint, \
              age_recipient, age1pqc_recipient, archived, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
             ON CONFLICT(id) DO UPDATE SET \
               ed25519_pub = excluded.ed25519_pub, \
               x25519_pub = excluded.x25519_pub, \
               xwing_pub = excluded.xwing_pub, \
               fingerprint = excluded.fingerprint, \
               age_recipient = excluded.age_recipient, \
               age1pqc_recipient = excluded.age1pqc_recipient, \
               archived = excluded.archived",
            params![
                p.identity_id,
                p.ed25519_pub,
                p.x25519_pub,
                p.xwing_pub,
                p.fingerprint,
                p.age_recipient,
                p.age1pqc_recipient,
                p.archived,
                parse_iso8601_secs(&p.created_at).unwrap_or_else(now_secs),
            ],
        )?;
    }
    conn.execute_batch(
        "DELETE FROM inbox_match WHERE identity_id NOT IN (SELECT id FROM identity_meta); \
         DELETE FROM identity_scan WHERE identity_id NOT IN (SELECT id FROM identity_meta);",
    )
}

/// Fetch an identity row by id.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn get(conn: &Connection, id: &str) -> rusqlite::Result<Option<IdentityMetaRow>> {
    conn.query_row(
        &format!("SELECT {SELECT_COLS} FROM identity_meta WHERE id = ?1"),
        params![id],
        row_to_identity,
    )
    .optional()
}

/// The identity with this signing key (hex), if it is here.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn by_key(conn: &Connection, ed25519_pub: &str) -> rusqlite::Result<Option<IdentityMetaRow>> {
    conn.query_row(
        &format!("SELECT {SELECT_COLS} FROM identity_meta WHERE ed25519_pub = ?1"),
        params![ed25519_pub],
        row_to_identity,
    )
    .optional()
}

/// List every identity row, in id order.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn list(conn: &Connection) -> rusqlite::Result<Vec<IdentityMetaRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {SELECT_COLS} FROM identity_meta ORDER BY id"
    ))?;
    let rows = stmt.query_map([], row_to_identity)?;
    rows.collect()
}

/// Set an identity's archived flag.
///
/// # Errors
///
/// Propagates any `rusqlite` error.
pub fn set_archived(conn: &Connection, id: &str, archived: bool) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE identity_meta SET archived = ?2 WHERE id = ?1",
        params![id, i64::from(archived)],
    )?;
    Ok(())
}

/// Whether `year` (proleptic Gregorian) is a leap year.
fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// The number of days in `month` (1..=12) of `year`, leap-year aware. Returns 0
/// for an out-of-range month, so a caller that has not already bounded the month
/// gets an empty valid-day range rather than a false accept.
fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Parse an ISO-8601 timestamp to unix seconds (UTC).
///
/// A minimal, dependency-free parser for the forms the vault projection and the
/// gateway `block_time` emit. Accepts the fixed `YYYY-MM-DDTHH:MM:SS` date-time
/// prefix followed by either a `Z` suffix OR a `±HH:MM` numeric offset (the
/// gateway emits UTC as `+00:00`), with optional fractional seconds in between —
/// the offset is normalised back to UTC. Every field is range-checked (day
/// against its month and leap year; the clock and offset fields against their
/// normal bounds), so a syntactically well-formed but impossible timestamp
/// (`2026-02-29`, `...T25:00:00Z`, `...+30:00`) is rejected rather than turned
/// into a garbage instant. Returns `None` for any other shape so the caller can
/// fall back to the current time (or to `NULL` for a block time).
pub(crate) fn parse_iso8601_secs(s: &str) -> Option<i64> {
    // The fixed date-time prefix: YYYY-MM-DDTHH:MM:SS (19 chars).
    let bytes = s.as_bytes();
    if bytes.len() < 19
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let num = |a: usize, b: usize| -> Option<i64> { s.get(a..b)?.parse().ok() };
    let year = num(0, 4)?;
    let month = num(5, 7)?;
    let day = num(8, 10)?;
    let hour = num(11, 13)?;
    let minute = num(14, 16)?;
    let second = num(17, 19)?;
    // Range-check every field before computing an instant: month 1..=12, day
    // against its month + leap year, and the clock fields within their bounds.
    if !(1..=12).contains(&month)
        || !(1..=days_in_month(year, month)).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
    {
        return None;
    }

    // The timezone suffix, after an optional fractional-seconds part (sub-second
    // precision we don't store). `Z`/empty = UTC; `±HH:MM` is normalised to UTC.
    let mut rest = &s[19..];
    if let Some(frac) = rest.strip_prefix('.') {
        let digits = frac.bytes().take_while(u8::is_ascii_digit).count();
        // A '.' MUST be followed by at least one fractional digit; a bare `.` with
        // no digits (`...00.`, `...00.Z`) is malformed and rejected rather than
        // silently accepted as a zero-length fraction.
        if digits == 0 {
            return None;
        }
        rest = &frac[digits..];
    }
    let rb = rest.as_bytes();
    let offset_secs: i64 = if rb == b"Z" || rb.is_empty() {
        0
    } else if rb.len() == 6 && (rb[0] == b'+' || rb[0] == b'-') && rb[3] == b':' {
        let oh: i64 = rest.get(1..3)?.parse().ok()?;
        let om: i64 = rest.get(4..6)?.parse().ok()?;
        // Bound the offset fields: hours 0..=23, minutes 0..=59 (an absurd offset
        // like `+30:00` is rejected, not mis-scaled into the instant).
        if !(0..=23).contains(&oh) || !(0..=59).contains(&om) {
            return None;
        }
        let mag = oh * 3_600 + om * 60;
        if rb[0] == b'+' {
            mag
        } else {
            -mag
        }
    } else {
        return None;
    };

    // days_from_civil (Hinnant): days since 1970-01-01.
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;

    Some(days * 86_400 + hour * 3_600 + minute * 60 + second - offset_secs)
}

#[cfg(test)]
mod tests {
    use super::parse_iso8601_secs;

    #[test]
    fn parses_known_iso8601_timestamps() {
        assert_eq!(parse_iso8601_secs("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_iso8601_secs("2026-06-13T00:00:00Z"),
            Some(1_781_308_800)
        );
        assert_eq!(
            parse_iso8601_secs("2026-06-13T01:01:01Z"),
            Some(1_781_308_800 + 3661)
        );
        assert_eq!(parse_iso8601_secs("not-a-timestamp"), None);
        assert_eq!(parse_iso8601_secs("2026-13-01T00:00:00Z"), None);
    }

    /// The gateway emits `block_time` with a numeric `+00:00` UTC offset, not a `Z`
    /// — the form that previously parsed to `None` and left every record's block
    /// time `NULL` (no time in the Inbox). A `±HH:MM` offset is normalised to UTC.
    #[test]
    fn parses_numeric_offset_and_fractional_forms() {
        // `+00:00` is the exact gateway block_time form — same instant as `Z`.
        assert_eq!(
            parse_iso8601_secs("2026-06-13T00:00:00+00:00"),
            Some(1_781_308_800)
        );
        // A positive offset is BEHIND UTC by that much (local = UTC + offset).
        assert_eq!(
            parse_iso8601_secs("2026-06-13T05:30:00+05:30"),
            Some(1_781_308_800)
        );
        // A negative offset is AHEAD of UTC.
        assert_eq!(
            parse_iso8601_secs("2026-06-12T16:00:00-08:00"),
            Some(1_781_308_800)
        );
        // Fractional seconds are skipped (sub-second precision we don't store).
        assert_eq!(
            parse_iso8601_secs("2026-06-13T00:00:00.123456+00:00"),
            Some(1_781_308_800)
        );
        // A single fractional digit is enough (still skipped).
        assert_eq!(
            parse_iso8601_secs("2026-06-13T00:00:00.5Z"),
            Some(1_781_308_800)
        );
        // A '.' with NO fractional digit is malformed and rejected, not accepted
        // as a zero-length fraction.
        assert_eq!(parse_iso8601_secs("2026-06-13T00:00:00."), None);
        assert_eq!(parse_iso8601_secs("2026-06-13T00:00:00.Z"), None);
        assert_eq!(parse_iso8601_secs("2026-06-13T00:00:00.+00:00"), None);
        // A bare date-time with no zone is treated as UTC.
        assert_eq!(
            parse_iso8601_secs("2026-06-13T00:00:00"),
            Some(1_781_308_800)
        );
        // A malformed offset is rejected, not silently mis-scaled.
        assert_eq!(parse_iso8601_secs("2026-06-13T00:00:00+0000"), None);
    }

    /// Syntactically well-formed but impossible field values must be rejected, not
    /// silently turned into a garbage instant.
    #[test]
    fn rejects_out_of_range_calendar_and_clock_fields() {
        // Day-of-month is validated against the month AND leap year.
        assert_eq!(
            parse_iso8601_secs("2026-02-29T00:00:00Z"),
            None,
            "2026 is not a leap year"
        );
        assert_eq!(
            parse_iso8601_secs("2024-02-29T00:00:00Z"),
            Some(1_709_164_800),
            "2024 is a leap year, so Feb 29 is valid"
        );
        assert_eq!(
            parse_iso8601_secs("2026-04-31T00:00:00Z"),
            None,
            "April has 30 days"
        );
        assert_eq!(parse_iso8601_secs("2026-01-00T00:00:00Z"), None, "day 0");
        // Clock fields are bounded.
        assert_eq!(parse_iso8601_secs("2026-06-13T24:00:00Z"), None, "hour 24");
        assert_eq!(
            parse_iso8601_secs("2026-06-13T00:60:00Z"),
            None,
            "minute 60"
        );
        assert_eq!(
            parse_iso8601_secs("2026-06-13T00:00:60Z"),
            None,
            "second 60"
        );
        // Offset fields are bounded.
        assert_eq!(
            parse_iso8601_secs("2026-06-13T00:00:00+30:00"),
            None,
            "offset hour 30"
        );
        assert_eq!(
            parse_iso8601_secs("2026-06-13T00:00:00+00:60"),
            None,
            "offset minute 60"
        );
    }
}
