//! A part of a publication with everything that is written down of it, and what follows
//! from that.

use rusqlite::Connection;

use super::errors::{passphrase_required, record_damaged, wrong_passphrase};
use super::plan::{Content, PartPlan, PlannedFile};
use super::price::{Price, Storing};
use super::record;
use super::seal;
use crate::db::publications::{self, Part, PartFile};
use crate::ipc::error::IpcError;
use crate::secret::SecretInput;

/// A part that is worked on, with everything that is written down of it.
pub(super) struct Work {
    pub(super) part: Part,
    /// Which one it is of how many: a part can be missing, so its position does not say it.
    pub(super) number: u32,
    pub(super) parts: u32,
    pub(super) plan: PartPlan,
    pub(super) price: Price,
    pub(super) files: Vec<PartFile>,
}

/// What the records of a publication cost, in USD micro-cents.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Costs {
    /// Those in Sent.
    pub(super) done_usd_micros: u64,
    /// The others, what was paid for them included.
    pub(super) open_usd_micros: u64,
}

impl Costs {
    pub(super) fn of(works: &[Work]) -> Result<Self, IpcError> {
        let mut costs = Self::default();
        for work in works {
            let costs = if work.is_open() {
                &mut costs.open_usd_micros
            } else {
                &mut costs.done_usd_micros
            };
            *costs = costs.saturating_add(work.price.total(&work.storing())?);
        }
        Ok(costs)
    }

    pub(super) fn in_all(self) -> u64 {
        self.done_usd_micros.saturating_add(self.open_usd_micros)
    }
}

impl Work {
    /// The parts of the publication `id`, in their order.
    pub(super) fn load(conn: &Connection, id: &str) -> Result<Vec<Self>, IpcError> {
        let internal = |_| IpcError::internal();
        let parts = publications::parts(conn, id).map_err(internal)?;
        let count = u32::try_from(parts.len()).map_err(|_| IpcError::internal())?;
        (0..)
            .zip(parts)
            .map(|(number, part)| {
                Ok(Self {
                    number,
                    plan: PartPlan::from_json(&part.plan_json)?,
                    price: Price::from_json(&part.price_json)?,
                    files: publications::files(conn, id, part.position).map_err(internal)?,
                    parts: count,
                    part,
                })
            })
            .collect()
    }

    pub(super) fn is_open(&self) -> bool {
        self.part.poe_id.is_none()
    }

    /// Where in `files` the ones begin that are stored.
    pub(super) fn first_stored(&self) -> usize {
        if self.plan.stores_files() {
            0
        } else {
            self.plan.files.len()
        }
    }

    /// How far each file is that is to be stored.
    pub(super) fn storing(&self) -> Vec<Storing> {
        self.files[self.first_stored()..]
            .iter()
            .map(|file| match file.uri {
                Some(_) => Storing::Done(file.charged_usd_micros),
                None => Storing::Ahead,
            })
            .collect()
    }

    /// What is known to be paid for storing files, in USD micro-cents.
    pub(super) fn paid_usd_micros(&self) -> u64 {
        self.files
            .iter()
            .filter_map(|file| file.charged_usd_micros)
            .fold(0, u64::saturating_add)
    }

    /// Whether more than that may be paid: the gateway did not say what became of a file,
    /// or what it charged for one.
    pub(super) fn may_have_paid_more(&self) -> bool {
        self.files.iter().any(|file| {
            file.may_be_stored
                || file.lost_copies > 0
                || (file.uri.is_some() && file.charged_usd_micros.is_none())
        })
    }

    /// The files that have to be read before it can go on, each with its place in the record.
    pub(super) fn files_to_read(&self) -> impl Iterator<Item = (usize, &PlannedFile)> {
        let needs_files =
            self.is_open() && self.part.record_cbor.is_none() && self.plan.stores_files();
        let files = self.plan.files.iter().zip(&self.files).enumerate();
        files
            .filter(move |_| needs_files)
            .filter(|(_, (_, file))| file.uri.is_none() && file.stored_sha256.is_none())
            .map(|(index, (planned, _))| (index, planned))
    }

    /// Whether a file of it is still to be sealed with the passphrase.
    pub(super) fn needs_passphrase(&self) -> bool {
        self.is_open()
            && self.part.record_cbor.is_none()
            && self.plan.content == Content::Passphrase
            && self.files[..self.plan.files.len()]
                .iter()
                .any(|file| file.uri.is_none() && file.enc_json.is_none())
    }

    /// The record that was written, if it is still what was written.
    pub(super) fn record(&self) -> Result<Option<Vec<u8>>, IpcError> {
        let written = self.part.record_cbor.as_ref().filter(|record| {
            self.part.record_sha256.as_deref() == Some(&record::hex_sha256(record))
        });
        if written.is_none() && self.part.may_be_published {
            return Err(record_damaged());
        }
        Ok(written.cloned())
    }
}

/// See that the passphrase is there if one is needed, and that it is the one the first
/// files were sealed with: a record nobody can open whole with one passphrase is not what
/// the user confirmed.
pub(super) fn check_passphrase(
    works: &[Work],
    passphrase: Option<&SecretInput>,
) -> Result<(), IpcError> {
    if !works.iter().any(Work::needs_passphrase) {
        return Ok(());
    }
    let passphrase = passphrase.ok_or_else(passphrase_required)?;
    let files = works
        .iter()
        .flat_map(|work| work.plan.files.iter().zip(&work.files));
    for (planned, file) in files {
        if let (Some(enc), Some(commitment)) = (&file.enc_json, &file.key_commitment) {
            let enc = seal::envelope_from_json(enc)?;
            let hashes = planned.hashes()?;
            return if seal::is_passphrase_of(passphrase, enc, &hashes, commitment)? {
                Ok(())
            } else {
                Err(wrong_passphrase())
            };
        }
    }
    Ok(())
}
