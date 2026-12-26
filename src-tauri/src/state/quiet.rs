//! Keeping still while the app is replaced by a newer version, which ends with a restart: what
//! is being published or saved is not to be interrupted by it.

use super::AppState;
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::saves::Saves;

/// Something is being published or saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Busy;

/// As long as this is there, nothing is published or saved. There is one at a time.
pub struct Quiet(Saves);

impl Drop for Quiet {
    fn drop(&mut self) {
        self.0.release();
    }
}

impl AppState {
    /// Let nothing be published or saved until the returned value is dropped.
    ///
    /// # Errors
    ///
    /// [`Busy`] when something is, or when somebody has done this already.
    pub fn keep_quiet(&self) -> Result<Quiet, Busy> {
        if !self.saves.hold() {
            return Err(Busy);
        }
        let quiet = Quiet(self.saves.clone());
        // Whatever is published began under this lock, after a look at whether it may.
        if self.while_gateways_stay(|| self.publishes.is_any_running()) {
            return Err(Busy);
        }
        Ok(quiet)
    }

    /// See that a publication may begin. Called
    /// [while no gateway changes](Self::while_gateways_stay).
    ///
    /// # Errors
    ///
    /// [`BeingReplaced`](IpcErrorCode::BeingReplaced) while the app is.
    pub fn refuse_if_quiet(&self) -> Result<(), IpcError> {
        if self.saves.is_open() {
            return Ok(());
        }
        Err(being_replaced())
    }
}

pub(crate) fn being_replaced() -> IpcError {
    IpcError::new(
        IpcErrorCode::BeingReplaced,
        "The app is being replaced by a newer version and restarts in a moment.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saves::{Destination, SaveError};
    use crate::state::testing::app_state;

    #[test]
    fn nothing_begins_while_it_is_quiet_and_everything_after() {
        let (dir, state) = app_state();
        let letter = Destination::chosen(dir.path().join("letter.txt"));
        let save = || state.saves().write(&letter, &|| true, |_| Ok(()));
        let save_public = || state.saves().write_open_to_all(&letter, b"public");

        let quiet = state.keep_quiet().unwrap();
        assert!(matches!(save(), Err(SaveError::Closed)));
        assert!(matches!(save_public(), Err(SaveError::Closed)));
        let refused = state.while_gateways_stay(|| state.refuse_if_quiet());
        assert_eq!(refused.unwrap_err().code, IpcErrorCode::BeingReplaced);

        drop(quiet);
        save().unwrap();
        state.refuse_if_quiet().unwrap();
    }

    #[test]
    fn it_is_not_quiet_while_something_is_published_or_saved() {
        let (dir, state) = app_state();
        let publication = state.publishes().begin("one", || Ok::<_, ()>(()));
        assert_eq!(state.keep_quiet().err(), Some(Busy));
        drop(publication);

        let letter = Destination::chosen(dir.path().join("letter.txt"));
        let saved = state.saves().write(&letter, &|| true, |_| {
            assert_eq!(state.keep_quiet().err(), Some(Busy));
            Ok(())
        });
        saved.unwrap();
        let work = state.saves().begin_work().unwrap();
        assert_eq!(state.keep_quiet().err(), Some(Busy));
        drop(work);
        assert!(state.keep_quiet().is_ok());
    }

    #[test]
    fn only_one_keeps_it_quiet_and_only_that_one_ends_it() {
        let (_dir, state) = app_state();
        let quiet = state.keep_quiet().unwrap();
        assert_eq!(state.keep_quiet().err(), Some(Busy));
        assert!(state.refuse_if_quiet().is_err());

        // The app is being closed meanwhile, which nothing undoes.
        state.saves().refuse_new();
        drop(quiet);
        assert!(state.refuse_if_quiet().is_err());
        assert!(state.saves().begin_work().is_err());
    }
}
