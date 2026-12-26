//! From a record's addresses to the verified content of its file.
//!
//! There is one path for every file, whatever its size and however it is sealed:
//!
//! 1. The copy in the cache of this device is tried first. It is checked like any
//!    other: the disk may have damaged it, and another record may name the same
//!    address for another file.
//! 2. Otherwise the file is downloaded to the disk. A download that breaks off goes on
//!    where it stopped, at the same gateway or at the next, and a gateway that serves
//!    something else costs only itself.
//! 3. Each complete copy is checked: a sealed one by decrypting it, a public one by its
//!    hashes. The content is handed on only after that, and only then does the copy
//!    enter the cache, which so holds nothing but copies that opened once.
//!
//! What no copy can change is found out before the download. The slots of a sealed file
//! are on the chain, so whether the keys open them is known at once. A file sealed with
//! a passphrase begins with a header that only the right passphrase makes: it is read
//! first, from what a download that broke off has left or from the gateways, and a
//! mistyped passphrase costs a few bytes, not gigabytes.

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io::{self, Read, Write};

use zeroize::Zeroizing;

use cardanowall::hash::{DualHasher, BLAKE2B_256_ID, SHA2_256_ID};
use cardanowall::sealed_poe::{
    derive_passphrase_cek, open_with_passphrase_cek, passphrase_open_stream,
    DerivePassphraseCekArgs, EciesSealedPoeError, PassphraseCekOpenArgs, PassphraseCekOpenResult,
    PassphraseOpenLimits, PassphraseOpenStreamArgs, SealedOpenFailureReason, SealedStreamError,
    PASSPHRASE_COMMITMENT_LENGTH, TAG_SIZE,
};
use cardanowall::verifier::fetch::OutboundError;
use cardanowall::verifier::{
    ask_source, digests_match_hashes, download_content, plan_sources, AskOptions, CallbackError,
    DownloadContentOptions, DownloadError, DownloadExpected, DownloadFailureReason, DownloadLimit,
    DownloadOutcome, DownloadProgress,
};

use crate::cache::{CiphertextCache, CopyVersion};
use crate::open::network::ContentNetwork;
use crate::open::scratch::{OpenScratch, ScratchFile};
use crate::open::spill::{ContentFile, SpillWriter, SPILL_CHUNK_BYTES};
use crate::open::{
    open_error_for_reason, open_error_for_refusal, OpenError, PreviewSource, ReadyPreview,
    ResolvedItem, ResolvedPassphraseItem, ResolvedPublicItem, MAX_FILE_BYTES, MAX_IN_MEMORY_BYTES,
};
use crate::secret::SecretInput;
use crate::vault::session::IdentityRecipientKeys;
use crate::watch::{Phase, Watch, WatchedReader};

/// What an open works with.
pub struct OpenContext<'a> {
    /// The unlock generation in force when the open began.
    pub generation: u64,
    /// The copies this device has.
    pub cache: &'a CiphertextCache,
    /// Where a download and decrypted content are staged.
    pub scratch: &'a OpenScratch,
    /// Where a file that is not in the cache is asked for.
    pub network: &'a ContentNetwork<'a>,
    /// Who started it: whether it may go on, and how far it is.
    pub watch: &'a Watch<'a>,
}

/// Open a file sealed to the identity of `keys`.
///
/// # Errors
///
/// Any [`OpenError`]. On an error nothing of the content is left anywhere.
pub fn open_sealed(
    keys: &IdentityRecipientKeys,
    item: &ResolvedItem,
    context: &OpenContext<'_>,
) -> Result<ReadyPreview, OpenError> {
    let cancelled = || !context.watch.may_continue();
    let decrypt = |copy: &mut dyn Read, plaintext: &mut dyn Write| {
        keys.unwrap_stream(&item.envelope, copy, plaintext, &item.hashes, &cancelled)
            .map_err(|err| refused(err, OpenError::TamperedHeader))
    };
    // The slots, without a copy: that none is there is a fault of the copy.
    if let Err(Refused::File(err)) = decrypt(&mut io::empty(), &mut io::sink()) {
        return Err(err);
    }
    let content = match context.look_in_cache(&item.uris, &decrypting(context, &decrypt))? {
        Cached::Opened(content) => content,
        Cached::Refused(damaged) => {
            let sources = Sources::of(&item.uris, context.network);
            context.download_sealed(&sources, &decrypt, &damaged)?
        }
    };
    ReadyPreview::of(context.generation, content)
}

/// Open a file sealed with `passphrase`. No key of the vault is involved.
///
/// The key is derived once, and only a copy whose header was made with it is read any
/// further, so copies that are something else cost no slow derivation.
///
/// # Errors
///
/// Any [`OpenError`]. [`OpenError::PassphraseRejected`] when no copy has a header of
/// this passphrase: by design it cannot be told whether the passphrase or the data is
/// wrong.
pub fn open_with_passphrase(
    passphrase: &SecretInput,
    item: &ResolvedPassphraseItem,
    context: &OpenContext<'_>,
) -> Result<ReadyPreview, OpenError> {
    let cancelled = || !context.watch.may_continue();
    if cancelled() {
        return Err(OpenError::Cancelled);
    }
    let uris = &item.source.uris;
    let malformed =
        |fault: &EciesSealedPoeError| open_error_for_refusal(fault, OpenError::InvalidRecord);
    context.watch.report(Phase::Checking, 0, None);
    let cek = derive_passphrase_cek(DerivePassphraseCekArgs {
        envelope: &item.envelope,
        passphrase: passphrase.expose(),
        limits: PassphraseOpenLimits::default(),
    })
    .map_err(|fault| malformed(&fault))?;
    let fits = |header: &[u8]| {
        let judged = open_with_passphrase_cek(PassphraseCekOpenArgs {
            envelope: &item.envelope,
            cek: &cek[..],
            blob: header,
            hashes: &item.source.hashes,
        })
        .map_err(|fault| malformed(&fault))?;
        Ok(header.len() == HEADER_BYTES && judged != PassphraseCekOpenResult::KeyCommitmentFailed)
    };

    let (is_right, refused_a_copy) = (Cell::new(false), Cell::new(false));
    let decrypt = |copy: &mut dyn Read, plaintext: &mut dyn Write| {
        let mut header = Vec::with_capacity(HEADER_BYTES);
        copy.take(HEADER_BYTES as u64)
            .read_to_end(&mut header)
            .map_err(|_| Refused::Copy)?;
        if !fits(&header).map_err(Refused::File)? {
            refused_a_copy.set(true);
            return Err(Refused::Copy);
        }
        is_right.set(true);
        passphrase_open_stream(PassphraseOpenStreamArgs {
            envelope: &item.envelope,
            blob: header.as_slice().chain(copy),
            plaintext_out: plaintext,
            passphrase: passphrase.expose(),
            hashes: &item.source.hashes,
            limits: PassphraseOpenLimits::default(),
            cancel: Some(&cancelled),
        })
        .map_err(|err| refused(err, OpenError::InvalidRecord))
    };
    let content = match context.look_in_cache(uris, &decrypting(context, &decrypt))? {
        Cached::Opened(content) => content,
        Cached::Refused(damaged) => {
            let mut sources = Sources::of(uris, context.network);
            let begun = context.scratch.beginning_of_unfinished(uris, HEADER_BYTES);
            let is_right = is_right.get() || begun.is_some_and(|header| fits(&header) == Ok(true));
            if !is_right {
                match context.find_header(&sources, &fits) {
                    Ok((uri, gateway)) => sources.begin_with(&uri, &gateway),
                    // Nobody could be asked, and the copy that is here refused it.
                    Err(
                        OpenError::CiphertextUnavailable | OpenError::ServiceIndependenceViolation,
                    ) if refused_a_copy.get() => return Err(OpenError::PassphraseRejected),
                    Err(err) => return Err(err),
                }
            }
            context.download_sealed(&sources, &decrypt, &damaged)?
        }
    };
    ReadyPreview::of(context.generation, content)
}

/// Open a file that was published without encryption. It is the file of the record if
/// it has every hash the record names.
///
/// # Errors
///
/// Any [`OpenError`].
pub fn open_public(
    item: &ResolvedPublicItem,
    context: &OpenContext<'_>,
) -> Result<ReadyPreview, OpenError> {
    let computable = |alg: &str| matches!(alg, SHA2_256_ID | BLAKE2B_256_ID);
    if !item.hashes.iter().all(|(alg, _)| computable(alg)) {
        return Err(OpenError::UnsupportedHashAlg);
    }
    let compare = |mut copy: File, len: u64| {
        context.compare(&mut copy, len, &item.hashes)?;
        on_disk(copy).map_err(Refused::File)
    };
    let content = match context.look_in_cache(&item.uris, &compare)? {
        Cached::Opened(content) => content,
        Cached::Refused(damaged) => {
            let sources = Sources::of(&item.uris, context.network);
            let expected = DownloadExpected::Hashes(&item.hashes);
            let (copy, uri) = context.download(&sources, expected)?;
            on_disk(context.keep(copy, &uri, &damaged))?
        }
    };
    ReadyPreview::of(context.generation, content)
}

/// The bytes of a passphrase-sealed file that tell whether a passphrase is the right
/// one: the commitment, and the tag of the smallest content that can follow it.
const HEADER_BYTES: usize = PASSPHRASE_COMMITMENT_LENGTH + TAG_SIZE;

/// Why a copy did not open.
#[derive(Debug)]
enum Refused {
    /// The copy is at fault. Another one may open.
    Copy,
    /// The record or this device is at fault, so no copy can open now.
    File(OpenError),
}

/// Decrypts a copy into a sink. `Ok` says that the content has every hash the record
/// names; what was written before an error is to be dropped.
type Decrypt<'d> = dyn Fn(&mut dyn Read, &mut dyn Write) -> Result<(), Refused> + 'd;

/// Checks a copy of the given length from the cache and hands its content over.
type CheckCopy<'c> = dyn Fn(File, u64) -> Result<PreviewSource, Refused> + 'c;

/// What the cache had.
enum Cached<'u> {
    /// A copy that opened.
    Opened(PreviewSource),
    /// The copies that are there and did not open, by address.
    Refused(Vec<Damaged<'u>>),
}

/// A cached copy that did not open: its address, and which version of it that was.
type Damaged<'u> = (&'u String, CopyVersion);

/// The addresses of a file and the gateways they are asked at.
struct Sources {
    uris: Vec<String>,
    arweave_gateways: Vec<String>,
    ipfs_gateways: Vec<String>,
}

impl Sources {
    fn of(uris: &[String], network: &ContentNetwork<'_>) -> Self {
        Self {
            uris: uris.to_vec(),
            arweave_gateways: network.arweave_gateways.clone(),
            ipfs_gateways: network.ipfs_gateways.clone(),
        }
    }

    /// Ask for `uri` at `gateway` first.
    fn begin_with(&mut self, uri: &str, gateway: &str) {
        self.uris.sort_by_key(|other| other != uri);
        self.arweave_gateways.sort_by_key(|other| other != gateway);
        self.ipfs_gateways.sort_by_key(|other| other != gateway);
    }
}

/// Where decrypted content goes before it is known to be the file's: into memory, and
/// what is too large for that to a nameless file.
enum Plaintext {
    Memory(Zeroizing<Vec<u8>>),
    Disk(SpillWriter),
}

impl Plaintext {
    /// Room for the content of a sealed copy of `len` bytes, which is never larger.
    fn of_copy(len: u64, scratch: &OpenScratch) -> io::Result<Self> {
        let mut memory = Zeroizing::new(Vec::new());
        // All of it at once: a buffer that grew would leave parts of the content behind.
        let fits = usize::try_from(len)
            .is_ok_and(|len| len <= MAX_IN_MEMORY_BYTES && memory.try_reserve_exact(len).is_ok());
        if fits {
            Ok(Self::Memory(memory))
        } else {
            scratch.spill().map(Self::Disk)
        }
    }

    fn finish(self) -> io::Result<PreviewSource> {
        Ok(match self {
            Self::Memory(content) => PreviewSource::Buffered(content),
            Self::Disk(spill) => PreviewSource::OnDisk(spill.finish()?),
        })
    }
}

impl Write for Plaintext {
    fn write(&mut self, piece: &[u8]) -> io::Result<usize> {
        match self {
            Self::Memory(content) => content.write(piece),
            Self::Disk(spill) => spill.write(piece),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// `decrypt` as the check of a cached copy.
fn decrypting<'c>(
    context: &'c OpenContext<'c>,
    decrypt: &'c Decrypt<'c>,
) -> impl Fn(File, u64) -> Result<PreviewSource, Refused> + 'c {
    move |mut copy, len| context.decrypted(&mut copy, len, decrypt)
}

/// `file` as the content of an open item.
fn on_disk(file: File) -> Result<PreviewSource, OpenError> {
    ContentFile::of(file)
        .map(PreviewSource::OnDisk)
        .map_err(|_| OpenError::DiskFailed)
}

/// What the end of a decryption says of the copy. `malformed` is the error of an
/// envelope this build cannot open.
fn refused(err: SealedStreamError, malformed: OpenError) -> Refused {
    Refused::File(match err {
        SealedStreamError::NotOpened(
            SealedOpenFailureReason::TamperedCiphertext
            | SealedOpenFailureReason::ContentHashMismatch,
        )
        | SealedStreamError::Source(_) => return Refused::Copy,
        SealedStreamError::NotOpened(reason) => open_error_for_reason(reason),
        SealedStreamError::Refused(fault) => open_error_for_refusal(&fault, malformed),
        SealedStreamError::Target(_) => OpenError::DiskFailed,
        SealedStreamError::Cancelled => OpenError::Cancelled,
    })
}

impl OpenContext<'_> {
    /// Try the copies of `uris` that are in the cache.
    fn look_in_cache<'u>(
        &self,
        uris: &'u [String],
        check: &CheckCopy<'_>,
    ) -> Result<Cached<'u>, OpenError> {
        let mut damaged = Vec::new();
        for uri in uris {
            if !self.watch.may_continue() {
                return Err(OpenError::Cancelled);
            }
            let Some(copy) = self.cache.open_read(uri) else {
                continue;
            };
            match check(copy.file, copy.version.len) {
                Ok(content) => {
                    self.forget(&damaged);
                    return Ok(Cached::Opened(content));
                }
                Err(Refused::Copy) => damaged.push((uri, copy.version)),
                Err(Refused::File(err)) => return Err(err),
            }
        }
        Ok(Cached::Refused(damaged))
    }

    /// Delete cached copies that did not open, once another copy did: the keys are
    /// right, so it is the copies that are wrong.
    fn forget(&self, damaged: &[Damaged<'_>]) {
        for (uri, version) in damaged {
            let _ = self.cache.remove(uri, *version);
        }
    }

    /// Move a copy that opened into the cache, in place of those that did not.
    fn keep(&self, copy: ScratchFile, uri: &str, damaged: &[Damaged<'_>]) -> File {
        self.forget(damaged);
        copy.keep_in(self.cache, uri)
    }

    /// The content of the sealed `copy`, which has `len` bytes.
    fn decrypted(
        &self,
        copy: &mut dyn Read,
        len: u64,
        decrypt: &Decrypt<'_>,
    ) -> Result<PreviewSource, Refused> {
        let disk_failed = |_| Refused::File(OpenError::DiskFailed);
        let mut plaintext = Plaintext::of_copy(len, self.scratch).map_err(disk_failed)?;
        decrypt(
            &mut WatchedReader::new(copy, self.watch, len),
            &mut plaintext,
        )?;
        plaintext.finish().map_err(disk_failed)
    }

    /// Compare the public `copy`, which has `len` bytes, with `hashes`.
    fn compare(
        &self,
        copy: &mut dyn Read,
        len: u64,
        hashes: &[(String, Vec<u8>)],
    ) -> Result<(), Refused> {
        let mut copy = WatchedReader::new(copy, self.watch, len);
        let mut hasher = DualHasher::new();
        let mut piece = vec![0u8; SPILL_CHUNK_BYTES];
        loop {
            if !self.watch.may_continue() {
                return Err(Refused::File(OpenError::Cancelled));
            }
            match copy.read(&mut piece) {
                Ok(0) => break,
                Ok(read) => hasher.update(&piece[..read]),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return Err(Refused::Copy),
            }
        }
        if digests_match_hashes(&hasher.finish(), hashes) {
            Ok(())
        } else {
            Err(Refused::Copy)
        }
    }

    /// Download a sealed file and decrypt it.
    fn download_sealed(
        &self,
        sources: &Sources,
        decrypt: &Decrypt<'_>,
        damaged: &[Damaged<'_>],
    ) -> Result<PreviewSource, OpenError> {
        let answer = RefCell::new(None);
        let judge = |copy: &mut dyn Read, len: u64| -> Result<bool, CallbackError> {
            let judged = self.decrypted(copy, len, decrypt);
            let accepted = match &judged {
                Ok(_) => Ok(true),
                Err(Refused::Copy) => Ok(false),
                Err(Refused::File(_)) => Err("no copy of the file can open".into()),
            };
            answer.replace(Some(judged));
            accepted
        };
        let expected = DownloadExpected::Judge(&judge);
        let downloaded = self.download(sources, expected);
        match (answer.into_inner(), downloaded) {
            (Some(Ok(content)), Ok((copy, uri))) => {
                self.keep(copy, &uri, damaged);
                Ok(content)
            }
            // The error that ended the download is the one the judge knows.
            (Some(Err(Refused::File(err))), _) | (_, Err(err)) => Err(err),
            (_, Ok(_)) => Err(OpenError::Internal),
        }
    }

    /// Download a file to the disk, and say from which address it came.
    fn download(
        &self,
        sources: &Sources,
        expected: DownloadExpected<'_>,
    ) -> Result<(ScratchFile, String), OpenError> {
        let disk_failed = |_| OpenError::DiskFailed;
        let uris = &sources.uris;
        let mut copy = self.scratch.file_for(uris).map_err(disk_failed)?;
        let resume_from = copy.file().metadata().map_err(disk_failed)?.len();
        self.watch.report(Phase::Downloading, resume_from, None);
        let cancelled = || !self.watch.may_continue();
        let on_progress = |progress: DownloadProgress<'_>| {
            self.watch
                .report(Phase::Downloading, progress.received, progress.total);
        };
        let room = self.scratch.limit_for(resume_from);
        let options = DownloadContentOptions {
            resume_from,
            arweave_gateway_chain: Some(sources.arweave_gateways.clone()),
            ipfs_gateway_chain: Some(sources.ipfs_gateways.clone()),
            deny_hosts: Some(self.network.deny_hosts.clone()),
            limits: ContentNetwork::limits(MAX_FILE_BYTES.min(room)),
            on_progress: Some(&on_progress),
            cancel: Some(&cancelled),
            fetch_outbound: Some(self.network.transport),
        };
        let result = download_content(uris, expected, &mut copy, &options);
        let result = result.map_err(|err| match err {
            DownloadError::Cancelled => OpenError::Cancelled,
            DownloadError::Target(_) => OpenError::DiskFailed,
            DownloadError::Input(_) | DownloadError::Judge(_) => OpenError::Internal,
        })?;
        let failed = |reason| result.failures.iter().any(|of| of.reason == reason);
        let error = match result.outcome {
            DownloadOutcome::Complete { uri, .. } => return Ok((copy, uri)),
            DownloadOutcome::RecordMismatch { .. } => return Err(OpenError::WrongContent),
            DownloadOutcome::Limit(DownloadLimit::MaxFetchBytes) if room < MAX_FILE_BYTES => {
                OpenError::DiskFailed
            }
            DownloadOutcome::Limit(DownloadLimit::MaxFetchBytes) => OpenError::TooLarge,
            DownloadOutcome::Unavailable | DownloadOutcome::Limit(DownloadLimit::Run(_)) => {
                if failed(DownloadFailureReason::Refused) {
                    OpenError::WrongContent
                } else if failed(DownloadFailureReason::Denied) {
                    OpenError::ServiceIndependenceViolation
                } else {
                    OpenError::CiphertextUnavailable
                }
            }
        };
        if result.received > 0 {
            self.scratch.keep_unfinished(uris, copy);
        }
        Err(error)
    }

    /// Read the beginning of the file from each source until one `fits` the passphrase,
    /// and say which: its address and its gateway.
    fn find_header(
        &self,
        sources: &Sources,
        fits: &dyn Fn(&[u8]) -> Result<bool, OpenError>,
    ) -> Result<(String, String), OpenError> {
        self.watch.report(Phase::Downloading, 0, None);
        let cancelled = || !self.watch.may_continue();
        let egress = self.network.egress(&cancelled);
        let plan = plan_sources(&sources.uris, &self.network.gateways());
        let (mut refused, mut too_large, mut denied) = (false, false, false);
        for source in &plan.sources {
            for request in &source.requests {
                let header =
                    ask_source(&egress, source, request, &AskOptions::default(), |answer| {
                        let mut header = Vec::new();
                        if answer.status != 200 {
                            return Ok(None);
                        }
                        while header.len() < HEADER_BYTES {
                            let Some(piece) = answer.body.next_piece()? else {
                                break;
                            };
                            header.extend_from_slice(piece);
                        }
                        header.truncate(HEADER_BYTES);
                        Ok(Some(header))
                    });
                match header {
                    Ok(Some(header)) => {
                        if fits(&header)? {
                            return Ok((source.uri.clone(), request.gateway.clone()));
                        }
                        refused = true;
                    }
                    Err(OutboundError::Cancelled) => return Err(OpenError::Cancelled),
                    Err(OutboundError::BodyTooLarge { .. }) => too_large = true,
                    Err(OutboundError::DenyHost { .. }) => denied = true,
                    Ok(None) | Err(_) => {}
                }
            }
        }
        Err(if refused {
            OpenError::PassphraseRejected
        } else if too_large {
            OpenError::TooLarge
        } else if denied {
            OpenError::ServiceIndependenceViolation
        } else {
            OpenError::CiphertextUnavailable
        })
    }
}
