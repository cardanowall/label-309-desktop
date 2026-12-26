//! What a background engine says of itself.
//!
//! An engine is stopped or replaced in the middle of its work, and it would go on to
//! tell of it: the window would then show the progress of a gateway the user has left,
//! or of a vault that is locked. So the engines write on a board. Only the last one
//! that took it can, and the window is told under the same lock, so it hears of the
//! changes in the order in which they happened.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The board.
pub struct Board<S>(Mutex<Written<S>>);

struct Written<S> {
    /// Which of the writers may write.
    writer: u64,
    status: S,
}

impl<S: Clone> Board<S> {
    /// A board that nobody has taken yet.
    #[must_use]
    pub fn new(status: S) -> Arc<Self> {
        Arc::new(Self(Mutex::new(Written { writer: 0, status })))
    }

    /// What is written on it.
    #[must_use]
    pub fn status(&self) -> S {
        self.lock().status.clone()
    }

    /// Take the board, write `status` on it, and `tell` of it. Whoever had it before can
    /// no longer write.
    pub fn take(self: &Arc<Self>, status: S, tell: impl FnOnce(S)) -> Writer<S> {
        let mut written = self.lock();
        written.writer += 1;
        written.status = status;
        tell(written.status.clone());
        Writer {
            board: Arc::clone(self),
            number: written.writer,
        }
    }

    /// Nothing that is done under this lock can leave the board half written.
    fn lock(&self) -> MutexGuard<'_, Written<S>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The right to write on a [`Board`], until somebody else takes it.
pub struct Writer<S> {
    board: Arc<Board<S>>,
    number: u64,
}

impl<S: Clone> Writer<S> {
    /// Change what is written and `tell` of it, unless somebody else has the board now.
    pub fn write(&self, change: impl FnOnce(&mut S), tell: impl FnOnce(S)) {
        let mut written = self.board.lock();
        if written.writer == self.number {
            change(&mut written.status);
            tell(written.status.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn only_the_last_to_take_the_board_can_write_on_it() {
        let told = RefCell::new(Vec::new());
        let tell = |status: &str| told.borrow_mut().push(status.to_string());
        let board = Board::new("nothing");
        let first = board.take("first", tell);
        first.write(|status| *status = "first goes on", tell);
        let second = board.take("second", tell);
        first.write(|status| *status = "first is late", tell);
        assert_eq!(board.status(), "second");
        second.write(|status| *status = "second goes on", tell);
        assert_eq!(board.status(), "second goes on");
        assert_eq!(
            *told.borrow(),
            ["first", "first goes on", "second", "second goes on"]
        );
    }
}
