//! Where new versions come from, and what is taken from there.
//!
//! A channel is a small public file that names the newest version of the app and, for every
//! platform, its package with a signature. The file itself is not signed, so nothing in it
//! is believed: a package is taken only if the key of its channel, which is part of the app,
//! signed exactly these bytes as exactly this version, for the system this copy runs on.
//! Whoever serves the file can keep a new version from the user, but can give out neither a
//! package of their own, nor an old one as new, nor that of another system.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

use base64::Engine as _;
use semver::Version;
use serde::Deserialize;
use tauri::utils::config::BundleType;
use tauri::{AppHandle, Manager as _, Runtime};
use tauri_plugin_updater::{Error, Update, Updater, UpdaterExt as _};
use url::Url;

use super::{UpdateProblem, Updates};
use crate::settings::UpdateChannel;
use crate::worker::CancellationToken;

/// How long a channel may take to say what is new.
const ANSWER_LIMIT: Duration = Duration::from_secs(30);
const CONNECT_LIMIT: Duration = Duration::from_secs(15);
/// How long a package may be silent. How long it takes as a whole depends on the connection.
const SILENCE_LIMIT: Duration = Duration::from_secs(60);
/// More than any package of the app has. It is held in memory until it is installed.
pub(super) const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;
/// What a server is told of who asks: nothing that tells one user from another.
pub(super) const USER_AGENT: &str = env!("CARGO_PKG_NAME");

/// The file of a channel, and the key its packages are signed with.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct Source {
    pub endpoint: Url,
    /// Empty in a build that has no updates.
    pub pubkey: String,
}

/// The channels, as `plugins.updater` of `tauri.conf.json` has them.
#[derive(Debug, Clone, Deserialize)]
pub(super) struct Channels {
    pub stable: Source,
    pub beta: Source,
}

/// What a channel says when it is asked.
pub(super) struct Answer {
    /// The newest version, if there is one that is newer than this one.
    pub newest: Option<Update>,
    /// Whether every source has answered. There may be a newer one otherwise.
    pub is_whole: bool,
}

impl Channels {
    /// The channels of this build of the app, or `None` if it has no keys.
    pub fn of_app<R: Runtime>(app: &AppHandle<R>) -> Option<Self> {
        Self::of_build(app.config())
    }

    fn of_build(config: &tauri::Config) -> Option<Self> {
        let channels = config.plugins.0.get("updater")?.get("channels")?.clone();
        let channels: Self = serde_json::from_value(channels).ok()?;
        let both = [&channels.stable, &channels.beta];
        both.iter()
            .all(|source| !source.pubkey.is_empty())
            .then_some(channels)
    }

    /// The sources of `channel`. Who takes the versions that are tried out takes the finished
    /// ones as well, or would stay on the last trial. Who does not, never trusts its key.
    fn sources(&self, channel: UpdateChannel) -> Vec<&Source> {
        match channel {
            UpdateChannel::Stable => vec![&self.stable],
            UpdateChannel::Beta => vec![&self.stable, &self.beta],
        }
    }

    /// Ask for the newest version in `channel`.
    ///
    /// # Errors
    ///
    /// [`UpdateProblem::Unreachable`] if a source did not answer and none of the others has a
    /// new version.
    pub async fn newest<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        channel: UpdateChannel,
    ) -> Result<Answer, UpdateProblem> {
        let mut newest: Option<(Version, Update)> = None;
        let mut is_whole = true;
        for source in self.sources(channel) {
            let answer = match updater(app, source) {
                Ok(updater) => updater.check().await,
                Err(err) => Err(err),
            };
            match answer {
                Ok(Some(update)) => {
                    let Some(version) = version_of(&update.version) else {
                        continue;
                    };
                    if newest.as_ref().is_none_or(|(newest, _)| version > *newest) {
                        newest = Some((version, update));
                    }
                }
                // There is a new version, but not for this platform.
                Ok(None) | Err(Error::TargetNotFound(_) | Error::TargetsNotFound(_)) => {}
                Err(err) => {
                    eprintln!("the channel of new versions did not answer: {err}");
                    is_whole = false;
                }
            }
        }
        match newest {
            None if !is_whole => Err(UpdateProblem::Unreachable),
            newest => Ok(Answer {
                newest: newest.map(|(_, update)| update),
                is_whole,
            }),
        }
    }
}

/// A version the way this app has them: `1.2.0`, or `1.2.0-beta.1` for one to try out. The
/// user is shown it before anything is known to be genuine, so it can be nothing else.
fn version_of(text: &str) -> Option<Version> {
    let version = Version::parse(text).ok()?;
    let is_number = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    let is_one = version.build.is_empty()
        && (version.pre.is_empty() || version.pre.strip_prefix("beta.").is_some_and(is_number));
    is_one.then_some(version)
}

/// The end of the name of the package that a newer version comes in for this copy of the app,
/// or `None` if this copy came in none: one that was built from the source, or that came with
/// the system, is renewed the way it came.
///
/// The release process gives the names (`scripts/packages.ts`).
pub(super) fn package_of_this_copy() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        let program = tauri::utils::platform::current_exe().ok()?;
        return is_in_a_bundle(&program).then_some("macos.app.tar.gz");
    }
    let bundle = tauri::utils::platform::bundle_type()?;
    match (bundle, std::env::consts::ARCH) {
        (BundleType::Nsis, "x86_64") => Some("windows-x64-setup.exe"),
        (BundleType::AppImage, "x86_64") => Some("linux-x64.AppImage"),
        (BundleType::AppImage, "aarch64") => Some("linux-arm64.AppImage"),
        (BundleType::Deb, "x86_64") => Some("linux-x64.deb"),
        (BundleType::Deb, "aarch64") => Some("linux-arm64.deb"),
        (BundleType::Rpm, "x86_64") => Some("linux-x64.rpm"),
        (BundleType::Rpm, "aarch64") => Some("linux-arm64.rpm"),
        _ => None,
    }
}

/// The name a package was signed under. Whether anybody signed it is not known yet, and it is
/// read as whoever finds that out does: a signature has room for a line that is not signed.
fn signed_name(signature: &str) -> Option<String> {
    let text = base64::engine::general_purpose::STANDARD
        .decode(signature)
        .ok()?;
    let text = String::from_utf8(text).ok()?;
    let signature = minisign_verify::Signature::decode(&text).ok()?;
    let name = signature
        .trusted_comment()
        .split('\t')
        .find_map(|field| field.strip_prefix("file:"))?;
    Some(name.to_string())
}

/// Whether `program` is where the bundle of an app has it: `Name.app/Contents/MacOS/name`.
fn is_in_a_bundle(program: &Path) -> bool {
    let mut above = program.ancestors().skip(1);
    let mut is_named = |name: &str| above.next().is_some_and(|folder| folder.ends_with(name));
    is_named("MacOS")
        && is_named("Contents")
        && above
            .next()
            .and_then(Path::extension)
            .is_some_and(|extension| extension == "app")
}

fn updater<R: Runtime>(app: &AppHandle<R>, source: &Source) -> Result<Updater, Error> {
    let leaving = app.clone();
    let builder = app
        .updater_builder()
        .pubkey(source.pubkey.as_str())
        .endpoints(vec![source.endpoint.clone()])?
        .timeout(ANSWER_LIMIT)
        .configure_client(|client| {
            client
                .user_agent(USER_AGENT)
                // Nor is the next server told which channel somebody came from.
                .referer(false)
                // A test has a server without a certificate.
                .https_only(cfg!(not(debug_assertions)))
                .connect_timeout(CONNECT_LIMIT)
                .read_timeout(SILENCE_LIMIT)
        })
        // On Windows the installer takes the place of the app, which ends right after this
        // without the events of an exit.
        .on_before_exit(move || {
            leaving
                .state::<Updates>()
                .left
                .store(true, Ordering::Relaxed);
            crate::leave(&leaving);
            leaving.cleanup_before_exit();
        });
    #[cfg(test)]
    let builder = match &app.state::<Updates>().installed_at {
        Some(program) => builder.executable_path(program),
        None => builder,
    };
    builder.build()
}

/// Download the package of `update` and check its signature. Its name has to end in `kind`:
/// see [`package_of_this_copy`]. `told` hears how many percent have arrived, or `None` when the
/// server does not say how many bytes there are.
///
/// # Errors
///
/// [`UpdateProblem::Unreachable`] if it did not arrive, and [`UpdateProblem::Refused`] if what
/// arrived is not the package of this app, this version and this system.
pub(super) async fn package(
    update: &Update,
    kind: &str,
    mut told: impl FnMut(Option<u8>),
) -> Result<Vec<u8>, UpdateProblem> {
    // The signature is over the name as well, so what is not signed at all is refused below.
    let name = format!("cardanowall-desktop-{}-{kind}", update.version);
    if signed_name(&update.signature).is_none_or(|signed| signed != name) {
        eprintln!("the new version is not signed as {name}");
        return Err(UpdateProblem::Refused);
    }
    let too_large = CancellationToken::new();
    let mut arrived = 0_u64;
    let download = update.download(
        |bytes, total| {
            arrived = arrived.saturating_add(bytes as u64);
            if arrived.max(total.unwrap_or(0)) > MAX_PACKAGE_BYTES {
                too_large.cancel();
            }
            told(total.and_then(|total| percent(arrived, total)));
        },
        || (),
    );
    let outcome = tokio::select! {
        () = too_large.cancelled() => None,
        outcome = download => Some(outcome),
    };
    let Some(outcome) = outcome.filter(|_| !too_large.is_cancelled()) else {
        eprintln!("the new version is larger than any of this app can be");
        return Err(UpdateProblem::Refused);
    };
    outcome.map_err(|err| {
        eprintln!("the new version was not downloaded: {err}");
        match err {
            Error::Reqwest(_) | Error::Network(_) | Error::Io(_) => UpdateProblem::Unreachable,
            _ => UpdateProblem::Refused,
        }
    })
}

fn percent(part: u64, whole: u64) -> Option<u8> {
    let percent = part.checked_mul(100)?.checked_div(whole)?;
    u8::try_from(percent.min(100)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_in_a_bundle_only_where_a_bundle_has_it() {
        let is_in = |path: &str| is_in_a_bundle(Path::new(path));
        assert!(is_in("/Applications/An App.app/Contents/MacOS/an-app"));
        for outside in [
            "/src/target/release/an-app",
            "/Applications/An App.app/an-app",
            "/Applications/An App/Contents/MacOS/an-app",
            "MacOS/an-app",
        ] {
            assert!(!is_in(outside), "{outside}");
        }
    }

    /// What the repository has: everything but the keys, and the one rule that no package
    /// passes for another version than the one it was signed as.
    #[test]
    fn the_configuration_names_both_channels_and_asks_for_signed_versions() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        let updater = &config["plugins"]["updater"];
        assert_eq!(updater["requireSignedVersion"], true);
        assert!(updater["allowDowngrades"].as_bool() != Some(true));
        let channels: Channels = serde_json::from_value(updater["channels"].clone()).unwrap();
        for source in [&channels.stable, &channels.beta] {
            assert_eq!(source.endpoint.scheme(), "https");
        }
        assert_ne!(channels.stable.endpoint, channels.beta.endpoint);
    }

    #[test]
    fn a_build_without_both_keys_has_no_updates() {
        let build = |stable: &str, beta: &str| {
            let mut config = tauri::Config::default();
            config.plugins.0.insert(
                "updater".to_string(),
                serde_json::json!({ "channels": {
                    "stable": { "endpoint": "https://example.org/stable", "pubkey": stable },
                    "beta": { "endpoint": "https://example.org/beta", "pubkey": beta },
                }}),
            );
            Channels::of_build(&config).is_some()
        };
        assert!(build("one", "another"));
        assert!(!build("", "another"));
        assert!(!build("one", ""));
        assert!(Channels::of_build(&tauri::Config::default()).is_none());
    }

    #[test]
    fn a_version_is_a_finished_one_or_one_to_try_out() {
        for version in ["1.2.0", "1.2.0-beta.1", "10.0.0-beta.12"] {
            assert_eq!(version_of(version), Some(version.parse().unwrap()));
        }
        for other in [
            "",
            "1.2",
            "v1.2.0",
            "1.2.0-beta",
            "1.2.0-beta.1.2",
            "1.2.0-visit.example.com",
            "1.2.0+2",
        ] {
            assert_eq!(version_of(other), None, "{other}");
        }
    }

    #[test]
    fn percents_are_whole_and_never_over_a_hundred() {
        assert_eq!(percent(0, 10), Some(0));
        assert_eq!(percent(999, 1000), Some(99));
        assert_eq!(percent(12, 10), Some(100));
        assert_eq!(percent(1, 0), None);
    }
}
