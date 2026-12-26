//! How a long list crosses the boundary: a page at a time.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::db::records::RecordCursor;
use crate::ipc::error::{IpcError, IpcErrorCode};

/// The most rows one page has, whatever the window asks for.
pub const MAX_PAGE: u32 = 200;

/// A page of a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct PageDto<T> {
    /// The rows.
    pub rows: Vec<T>,
    /// Whether there are more below them.
    pub has_more: bool,
}

/// A page of a list one row of which may be open in the window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct OpenPageDto<T, Place> {
    /// The rows.
    pub rows: Vec<T>,
    /// Whether there are more below them.
    pub has_more: bool,
    /// The place of the open row, if it is in the list. The window reads down to it.
    pub open_place: Option<Place>,
}

impl<T> PageDto<T> {
    /// The same page, with the place of the row that is open.
    #[must_use]
    pub fn with_open<Place>(self, open_place: Option<Place>) -> OpenPageDto<T, Place> {
        OpenPageDto {
            rows: self.rows,
            has_more: self.has_more,
            open_place,
        }
    }
}

/// Make a page of `asked` rows of what `read` gives when it is told how many rows to
/// read at most.
///
/// # Errors
///
/// Those of `read`.
pub fn page_of<Row, Dto: From<Row>, E>(
    asked: u32,
    read: impl FnOnce(i64) -> Result<Vec<Row>, E>,
) -> Result<PageDto<Dto>, E> {
    let size = asked.clamp(1, MAX_PAGE) as usize;
    // One more than is shown tells whether there are more.
    let mut rows = read(size as i64 + 1)?;
    let has_more = rows.len() > size;
    rows.truncate(size);
    Ok(PageDto {
        rows: rows.into_iter().map(Dto::from).collect(),
        has_more,
    })
}

/// The place of a record in a list of records: the block time and the sequence
/// number of the last row the window has. The next page starts below it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RecordCursorDto {
    /// `block_time` of the row (decimal string).
    pub block_time: String,
    /// `mirror_seq` of the row (decimal string).
    pub mirror_seq: String,
}

impl From<RecordCursor> for RecordCursorDto {
    fn from((block_time, mirror_seq): RecordCursor) -> Self {
        Self {
            block_time: block_time.to_string(),
            mirror_seq: mirror_seq.to_string(),
        }
    }
}

impl RecordCursorDto {
    /// Read the numbers.
    ///
    /// # Errors
    ///
    /// Refuses a cursor that is not one, instead of starting from the top: the
    /// window would add the first page to its list again.
    pub fn read(&self) -> Result<RecordCursor, IpcError> {
        Ok((
            read_number(&self.block_time)?,
            read_number(&self.mirror_seq)?,
        ))
    }
}

/// Read one number of a cursor.
///
/// # Errors
///
/// Refuses what is not a decimal number.
pub fn read_number(text: &str) -> Result<i64, IpcError> {
    text.parse().map_err(|_| {
        IpcError::new(
            IpcErrorCode::InvalidParams,
            "The place in the list is not one the app gave out.",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_knows_whether_there_are_more_and_has_a_bound() {
        let list = |length: i64, asked: u32| {
            page_of::<i64, i64, ()>(asked, |limit| {
                Ok((0..length).take(limit as usize).collect())
            })
            .map(|page| (page.rows.len(), page.has_more))
            .unwrap()
        };
        assert_eq!(list(0, 50), (0, false));
        assert_eq!(list(50, 50), (50, false));
        assert_eq!(list(51, 50), (50, true));
        assert_eq!(list(3, 0), (1, true));
        assert_eq!(list(1000, u32::MAX), (MAX_PAGE as usize, true));
    }

    #[test]
    fn a_cursor_that_is_not_one_is_refused() {
        let cursor = |block_time: &str, mirror_seq: &str| RecordCursorDto {
            block_time: block_time.into(),
            mirror_seq: mirror_seq.into(),
        };
        assert_eq!(
            cursor("1700000000", "42").read().unwrap(),
            (1_700_000_000, 42)
        );
        for wrong in [cursor("", "42"), cursor("1700000000", "x")] {
            assert_eq!(wrong.read().unwrap_err().code, IpcErrorCode::InvalidParams);
        }
    }
}
