//! What the user sees of a publication that is not finished.

use rusqlite::Connection;

use super::plan::PlannedFile;
use super::price::at_most;
use super::work::{Costs, Work};
use crate::db::publications::{Publication, Wish};
use crate::db::sent;
use crate::ipc::error::IpcError;

/// Whether the user has to give the passphrase before a publication can go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeedsPassphrase {
    No,
    /// Any passphrase will do: no file that is still here was sealed with one.
    New,
    /// The one the first files were sealed with.
    Same,
}

/// What is known of a publication, whatever it is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overview {
    /// How many records it has, how many of them are in Sent, and how many of those failed.
    pub parts: u32,
    pub parts_done: u32,
    pub parts_failed: u32,
    /// The names of its files.
    pub files: Vec<String>,
    /// The names of those that are still needed, though nobody has said where they are on
    /// this device: the publication was begun on another one.
    pub missing_files: Vec<String>,
    /// How many leaves its Merkle batches have.
    pub leaf_count: u64,
    pub is_sealed: bool,
    /// Whether a record was sent and the gateway has not said what became of it.
    pub is_unanswered: bool,
    /// What the records that are not in Sent cost in all, and how much of that is known to
    /// be paid for storing their files. In USD micro-cents.
    pub price_usd_micros: u64,
    pub paid_usd_micros: u64,
    /// The most they may cost, if the user agrees to that price.
    pub at_most_usd_micros: u64,
    /// Whether more may be paid for them than that.
    pub may_have_paid_more: bool,
    /// Whether that is more than the user agreed to.
    pub is_dearer: bool,
    pub needs_passphrase: NeedsPassphrase,
    /// What the records in Sent cost, in USD micro-cents.
    done_usd_micros: u64,
}

impl Overview {
    /// The most the whole publication may cost, if the user agrees to the price of the rest.
    #[must_use]
    pub(super) fn budget_usd_micros(&self) -> u64 {
        self.done_usd_micros.saturating_add(self.at_most_usd_micros)
    }
}

/// Add the name of a file to those that are there, once.
fn add_name(names: &mut Vec<String>, file: &PlannedFile) {
    let name = file.path.file_name().unwrap_or_default().to_string_lossy();
    if !names.iter().any(|known| *known == name) {
        names.push(name.into_owned());
    }
}

/// What is known of a publication.
///
/// # Errors
///
/// An internal error when what is written down of it cannot be read.
pub fn of(conn: &Connection, publication: &Publication) -> Result<Overview, IpcError> {
    let works = Work::load(conn, &publication.id)?;
    let costs = Costs::of(&works)?;
    let in_sent = sent::of_publication(conn, &publication.id).map_err(|_| IpcError::internal())?;
    let failed = in_sent.iter().filter(|row| row.status == "failed").count();
    let mut overview = Overview {
        parts: 0,
        parts_done: 0,
        parts_failed: u32::try_from(failed).unwrap_or(u32::MAX),
        files: Vec::new(),
        missing_files: Vec::new(),
        leaf_count: 0,
        is_sealed: false,
        is_unanswered: false,
        price_usd_micros: costs.open_usd_micros,
        paid_usd_micros: 0,
        at_most_usd_micros: at_most(costs.open_usd_micros),
        // Nobody can tell what was paid after the copy was made that it comes from.
        may_have_paid_more: publication.wish == Wish::Unknown,
        is_dearer: costs.in_all() > publication.budget_usd_micros,
        needs_passphrase: NeedsPassphrase::No,
        done_usd_micros: costs.done_usd_micros,
    };
    for work in &works {
        overview.parts += 1;
        overview.leaf_count = overview.leaf_count.saturating_add(work.part.leaf_count);
        overview.is_sealed |= work.plan.is_sealed();
        for file in &work.plan.files {
            add_name(&mut overview.files, file);
        }
        for (_, file) in work.files_to_read().filter(|(_, file)| !file.has_place()) {
            add_name(&mut overview.missing_files, file);
        }
        if !work.is_open() {
            overview.parts_done += 1;
            continue;
        }
        overview.is_unanswered |= work.part.may_be_published;
        overview.paid_usd_micros = overview
            .paid_usd_micros
            .saturating_add(work.paid_usd_micros());
        overview.may_have_paid_more |= work.may_have_paid_more();
        if work.needs_passphrase() {
            overview.needs_passphrase = NeedsPassphrase::New;
        }
    }
    let is_begun = works
        .iter()
        .filter(|work| work.is_open())
        .flat_map(|work| &work.files)
        .any(|file| file.key_commitment.is_some());
    if overview.needs_passphrase == NeedsPassphrase::New && is_begun {
        overview.needs_passphrase = NeedsPassphrase::Same;
    }
    Ok(overview)
}
