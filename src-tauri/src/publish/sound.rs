//! Whether an unfinished publication that comes from another device is one that this app
//! wrote.
//!
//! Whoever goes on with it trusts what is written down of it: a record that is there is sent
//! as it is, a file without a row is no file, and its id is in the name of a file on the disk.

use cardanowall::poe_standard::{validate_poe_record, ValidateResult, ValidatorOptions};
use rusqlite::Connection;
use uuid::Uuid;

use super::record::{self, Batch};
use super::seal::envelope_from_json;
use super::work::Work;
use crate::db::publications::{self, Publication};
use crate::db::records;
use crate::ipc::error::IpcError;
use crate::network::DeploymentNetwork;

/// Whether everything that is written down of `publication` is.
///
/// # Errors
///
/// An internal error when it cannot be read.
pub fn is_sound(conn: &Connection, publication: &Publication) -> Result<bool, IpcError> {
    let id = &publication.id;
    if !Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == *id) {
        return Ok(false);
    }
    let works = Work::load(conn, id)?;
    // Not all of them have to be there. Of one that was given up only the parts are left that
    // wait for an answer, and of one that came from another device those are left out that
    // were being published already.
    if works.is_empty() {
        return Ok(false);
    }
    for work in &works {
        let position = work.part.position;
        let read = |_| IpcError::internal();
        let leaves = publications::merkle_leaves(conn, id, position).map_err(read)?;
        let batch = leaves
            .as_deref()
            .map(Batch::of)
            .transpose()?
            .map(|(batch, _)| batch);
        let what = work
            .plan
            .what(publication.network, batch.map(|batch| batch.root));
        if publications::what(conn, id, position).map_err(read)? != what
            || !has_its_files(work)
            || !says_what_was_planned(work, batch, publication.network)?
            || !work
                .plan
                .signed_by
                .iter()
                .all(|key| *key == publication.author)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether there is a row for each file of the plan, and what they say can be read.
fn has_its_files(work: &Work) -> bool {
    let is_sealed_well = |json: &Option<String>| {
        json.as_deref()
            .is_none_or(|json| envelope_from_json(json).is_ok())
    };
    work.files.len() == work.plan.file_count()
        && (0..)
            .zip(&work.files)
            .all(|(index, file)| file.index == index && is_sealed_well(&file.enc_json))
        && work.plan.files.iter().all(|file| file.hashes().is_ok())
}

/// Whether the record that was written, if one was, has what was planned in it, by whom it
/// was planned. One that is not what was written any more is never sent.
fn says_what_was_planned(
    work: &Work,
    batch: Option<Batch>,
    network: DeploymentNetwork,
) -> Result<bool, IpcError> {
    let Ok(Some(written)) = work.record() else {
        return Ok(true);
    };
    let ValidateResult::Ok { record: found, .. } =
        validate_poe_record(&written, &ValidatorOptions::default())
    else {
        return Ok(false);
    };
    let signers = records::signers_of(&found, network);
    let planned = record::unsigned(&work.plan, &work.files, batch)?;
    let found = cardanowall::poe_standard::PoeRecord {
        sigs: None,
        ..*found
    };
    Ok(signers.iter().eq(&work.plan.signed_by)
        && record::encoded(&found)? == record::encoded(&planned)?)
}
