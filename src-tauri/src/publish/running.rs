//! The publications that are worked on now, and how one of them is cancelled.
//!
//! A cancel and the moment a record is sent are decided under one lock, so exactly one
//! of them comes first. Whoever asked to cancel can therefore be answered at once: an
//! accepted cancel means that nothing more will be sent, however long the job still
//! takes to notice it, and one that came too late changes nothing.
//!
//! What is decided here is written down under the same lock. Whoever does so has their
//! connection to the database before they ask: connections run out, and somebody who has
//! one may be waiting for this lock.

use std::collections::hash_map::{Entry, HashMap};
use std::collections::HashSet;
use std::convert::Infallible;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::worker::CancellationToken;

/// How far a job is.
struct Job {
    cancel: CancellationToken,
    /// What a cancel can still prevent.
    ahead: Ahead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ahead {
    /// A record that is not sent yet.
    Records,
    /// Nothing: the last record is being sent.
    Nothing,
    /// Nothing: the job only asks what became of a record.
    AnAnswer,
}

type Jobs = Arc<Mutex<HashMap<String, Job>>>;

fn lock(jobs: &Jobs) -> MutexGuard<'_, HashMap<String, Job>> {
    jobs.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The publications that are worked on, by id.
#[derive(Default)]
pub struct RunningPublishes(Jobs);

impl RunningPublishes {
    /// Take a publication on once `write_down` has written what the job goes by, or return
    /// `None` when there is a job for it already. It stays listed until the returned handle
    /// is dropped, so the handle belongs to the job, not to whoever waits for it.
    ///
    /// # Errors
    ///
    /// The error of `write_down`. There is no job then.
    pub fn begin<E>(
        &self,
        id: &str,
        write_down: impl FnOnce() -> Result<(), E>,
    ) -> Result<Option<RunningPublish>, E> {
        self.list(id, Ahead::Records, write_down)
    }

    /// Take on asking what became of a record that was sent, or return `None` when there is
    /// a job for it already.
    #[must_use]
    pub fn begin_asking(&self, id: &str) -> Option<RunningPublish> {
        let listed = self.list(id, Ahead::AnAnswer, || Ok::<_, Infallible>(()));
        listed.unwrap_or_else(|never| match never {})
    }

    fn list<E>(
        &self,
        id: &str,
        ahead: Ahead,
        write_down: impl FnOnce() -> Result<(), E>,
    ) -> Result<Option<RunningPublish>, E> {
        let mut jobs = lock(&self.0);
        let Entry::Vacant(place) = jobs.entry(id.to_string()) else {
            return Ok(None);
        };
        write_down()?;
        let cancel = CancellationToken::new();
        place.insert(Job {
            cancel: cancel.clone(),
            ahead,
        });
        Ok(Some(RunningPublish {
            jobs: Arc::clone(&self.0),
            id: id.to_string(),
            cancel,
        }))
    }

    /// Whether a job publishes what the user confirmed. One that only asks for an answer
    /// does not count.
    #[must_use]
    pub fn is_running(&self, id: &str) -> bool {
        lock(&self.0)
            .get(id)
            .is_some_and(|job| job.ahead != Ahead::AnAnswer)
    }

    /// Whether any of them is running.
    #[must_use]
    pub fn is_any_running(&self) -> bool {
        lock(&self.0)
            .values()
            .any(|job| job.ahead != Ahead::AnAnswer)
    }

    /// Those there is a job for, whatever that does.
    #[must_use]
    pub fn ids(&self) -> HashSet<String> {
        lock(&self.0).keys().cloned().collect()
    }

    /// Whether there is a job for it, whatever that does.
    #[must_use]
    pub fn has_job(&self, id: &str) -> bool {
        lock(&self.0).contains_key(id)
    }

    /// Do `give_up` with a publication, or return `None` when it is running. Nothing
    /// begins to run meanwhile.
    pub fn unless_running<T>(&self, id: &str, give_up: impl FnOnce() -> T) -> Option<T> {
        let jobs = lock(&self.0);
        let running = jobs.get(id).is_some_and(|job| job.ahead != Ahead::AnAnswer);
        (!running).then(give_up)
    }

    /// Cancel a publication. `true` means that no more of it will be sent; `false` that
    /// it is not running, or that its last record is being sent.
    ///
    /// `write_down` comes first, and returns whether there was anything to write it to: the
    /// job can take minutes to stop, and when the app is closed meanwhile, what was written
    /// is all that tells the next start.
    ///
    /// # Errors
    ///
    /// The error of `write_down`. The publication then goes on.
    pub fn cancel<E>(
        &self,
        id: &str,
        write_down: impl FnOnce() -> Result<bool, E>,
    ) -> Result<bool, E> {
        match lock(&self.0).get(id) {
            Some(job) if job.ahead == Ahead::Records => {
                let is_written = write_down()?;
                if is_written {
                    job.cancel.cancel();
                }
                Ok(is_written)
            }
            _ => Ok(false),
        }
    }
}

/// A publication that is worked on, as its job holds it.
pub struct RunningPublish {
    jobs: Jobs,
    id: String,
    cancel: CancellationToken,
}

impl RunningPublish {
    /// The id of the publication.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The token a cancel trips.
    #[must_use]
    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// A record is about to be sent, and `last` is whether it is the last one: a cancel
    /// is then turned down from here on. `false` when the user does not want it any more.
    ///
    /// `is_wanted` reads what they want as it is written down. A publication that is only
    /// asked about can be given up at any moment, and there is no job to tell of it.
    ///
    /// # Errors
    ///
    /// The error of `is_wanted`.
    pub fn may_send<E>(
        &self,
        last: bool,
        is_wanted: impl FnOnce() -> Result<bool, E>,
    ) -> Result<bool, E> {
        let mut jobs = lock(&self.jobs);
        if self.cancel.is_cancelled() || !is_wanted()? {
            return Ok(false);
        }
        if let Some(job) = jobs.get_mut(&self.id) {
            if last && job.ahead == Ahead::Records {
                job.ahead = Ahead::Nothing;
            }
        }
        Ok(true)
    }

    /// The record that was to be sent was not taken, so there is something to cancel
    /// again.
    pub fn was_not_sent(&self) {
        if let Some(job) = lock(&self.jobs).get_mut(&self.id) {
            if job.ahead == Ahead::Nothing {
                job.ahead = Ahead::Records;
            }
        }
    }
}

impl Drop for RunningPublish {
    fn drop(&mut self) {
        lock(&self.jobs).remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cancel(publishes: &RunningPublishes, id: &str) -> bool {
        publishes.cancel(id, || Ok::<_, ()>(true)).unwrap()
    }

    fn begin(publishes: &RunningPublishes, id: &str) -> Option<RunningPublish> {
        publishes.begin(id, || Ok::<_, ()>(())).unwrap()
    }

    /// Whether a record may be sent that is still wanted.
    fn may_send(job: &RunningPublish, last: bool) -> bool {
        job.may_send(last, || Ok::<_, ()>(true)).unwrap()
    }

    #[test]
    fn a_job_that_cannot_be_written_down_does_not_begin() {
        let publishes = RunningPublishes::default();
        assert!(publishes.begin("p", || Err("disk full")).is_err());
        assert!(!publishes.has_job("p"));
        let job = begin(&publishes, "p").unwrap();
        // Nothing is written of one that has a job.
        let again = publishes.begin("p", || -> Result<(), ()> { panic!("it is written") });
        assert!(again.unwrap().is_none());
        drop(job);
    }

    #[test]
    fn a_cancel_before_a_record_is_sent_keeps_it_from_being_sent() {
        let publishes = RunningPublishes::default();
        let job = begin(&publishes, "p").unwrap();
        assert!(cancel(&publishes, "p"));
        assert!(job.cancel_token().is_cancelled());
        assert!(!may_send(&job, true));
    }

    #[test]
    fn a_record_that_is_given_up_while_the_app_asks_about_it_is_not_sent() {
        let publishes = RunningPublishes::default();
        let job = publishes.begin_asking("p").unwrap();
        assert!(!job.may_send(true, || Ok::<_, ()>(false)).unwrap());
        assert!(job.may_send(true, || Err("no answer")).is_err());
        assert!(may_send(&job, true));
    }

    #[test]
    fn a_cancel_while_the_last_record_is_sent_changes_nothing() {
        let publishes = RunningPublishes::default();
        let job = begin(&publishes, "p").unwrap();
        assert!(may_send(&job, true));
        assert!(!publishes
            .cancel("p", || -> Result<bool, ()> { panic!("nothing is written") })
            .unwrap());
        assert!(!job.cancel_token().is_cancelled());
        job.was_not_sent();
        assert!(cancel(&publishes, "p"));
    }

    #[test]
    fn a_cancel_while_another_record_is_sent_keeps_the_rest_from_being_sent() {
        let publishes = RunningPublishes::default();
        let job = begin(&publishes, "p").unwrap();
        assert!(may_send(&job, false));
        assert!(cancel(&publishes, "p"));
        assert!(!may_send(&job, true));
    }

    #[test]
    fn asking_for_an_answer_is_not_running_and_cannot_be_cancelled() {
        let publishes = RunningPublishes::default();
        let job = publishes.begin_asking("p").unwrap();
        assert!(may_send(&job, true));
        job.was_not_sent();
        assert!(!cancel(&publishes, "p"));
        assert!(!publishes.is_running("p") && publishes.has_job("p"));
        assert_eq!(publishes.unless_running("p", || 1), Some(1));
        assert!(begin(&publishes, "p").is_none());
    }

    #[test]
    fn a_cancel_that_cannot_be_written_down_is_not_one() {
        let publishes = RunningPublishes::default();
        let job = begin(&publishes, "p").unwrap();
        assert_eq!(publishes.cancel("p", || Err("disk full")), Err("disk full"));
        assert_eq!(publishes.cancel("p", || Ok::<_, ()>(false)), Ok(false));
        assert!(!job.cancel_token().is_cancelled());
        assert!(may_send(&job, true));
    }

    #[test]
    fn a_publication_has_one_job_until_that_ends_even_when_cancelled() {
        let publishes = RunningPublishes::default();
        let job = begin(&publishes, "p").unwrap();
        cancel(&publishes, "p");
        assert!(begin(&publishes, "p").is_none());
        assert!(publishes.is_running("p"));
        assert_eq!(publishes.unless_running("p", || 1), None);
        assert!(begin(&publishes, "another").is_some());
        drop(job);
        assert!(!cancel(&publishes, "p"));
        assert!(begin(&publishes, "p").is_some());
    }
}
