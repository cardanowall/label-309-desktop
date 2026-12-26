//! New versions of the app: whether there is one, fetching it, and putting it in the place of
//! this one.
//!
//! The app asks by itself once a day, unless the user turned that off, and says nothing of
//! this one or of its user when it does. Everything after that is up to the user: to download
//! what was found, and to restart the app with it. None of this needs the data of the app,
//! so an app that cannot open its data can still be replaced by one that can.
//!
//! What is taken and from where is in [`channel`].

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager as _, Runtime};
use tauri_plugin_updater::Update;
use tauri_specta::Event as _;
use tokio::time::MissedTickBehavior;

use self::channel::{Answer, Channels};
use crate::ipc::events::UpdateStatusChanged;
use crate::settings::{SettingsStore, UpdateChannel};
use crate::state::AppState;
use crate::worker::CancellationToken;

mod channel;
#[cfg(test)]
mod tests;

/// How long after an answer the app asks again.
const PAUSE: Duration = Duration::from_secs(24 * 60 * 60);
/// The same after an attempt that got none.
const PAUSE_AFTER_FAILURE: Duration = Duration::from_secs(60 * 60);
/// How often the app looks whether it is time. A computer that sleeps stops this clock, and
/// not the one the pause is measured by.
const LOOK_INTERVAL: Duration = Duration::from_secs(10 * 60);

/// Why the last thing that was tried came to nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum UpdateProblem {
    /// The server was not reached, or broke off.
    Unreachable,
    /// What arrived is not signed as this version of this app. It was thrown away.
    Refused,
    /// The new version could not be put in the place of this one, which goes on.
    NotInstalled,
    /// Something is being published or saved, and a restart would interrupt it.
    Busy,
}

/// How far a new version is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UpdateStage {
    /// None is known.
    None,
    /// There is one.
    Found {
        /// The version.
        version: String,
    },
    /// It is being downloaded.
    Downloading {
        /// The version.
        version: String,
        /// How much of it is here, if the server says how much there is.
        percent: Option<u8>,
    },
    /// It is here and genuine, and takes the place of this one at a restart.
    Ready {
        /// The version.
        version: String,
    },
    /// It is taking the place of this one. The app restarts after that.
    Installing {
        /// The version.
        version: String,
    },
}

/// What is known of new versions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpdateStatus {
    /// Whether this copy of the app can replace itself. One that cannot never asks for new
    /// versions, and nothing below says anything.
    pub replaces_itself: bool,
    /// Which versions the user takes.
    pub channel: UpdateChannel,
    /// Whether the app asks for new versions by itself.
    pub automatic: bool,
    /// Whether it is asking now.
    pub checking: bool,
    /// Whether it has had an answer since it was started or the channel was chosen.
    pub answered: bool,
    /// The new version.
    pub stage: UpdateStage,
    /// Why the last attempt came to nothing.
    pub problem: Option<UpdateProblem>,
}

/// How far a new version is, with what is needed to go on.
#[derive(Default)]
enum Stage {
    #[default]
    None,
    Found(Update),
    /// The token stops the download, which then ends without a word.
    Downloading(Update, Option<u8>, CancellationToken),
    Ready(Update, Vec<u8>),
    Installing(String),
}

impl Stage {
    fn version(&self) -> Option<&str> {
        match self {
            Self::None => None,
            Self::Found(update) | Self::Downloading(update, ..) | Self::Ready(update, _) => {
                Some(&update.version)
            }
            Self::Installing(version) => Some(version),
        }
    }

    /// Whether the user has asked for the version.
    fn is_wanted(&self) -> bool {
        !matches!(self, Self::None | Self::Found(_))
    }

    fn public(&self) -> UpdateStage {
        let version = |update: &Update| update.version.clone();
        match self {
            Self::None => UpdateStage::None,
            Self::Found(update) => UpdateStage::Found {
                version: version(update),
            },
            Self::Downloading(update, percent, _) => UpdateStage::Downloading {
                version: version(update),
                percent: *percent,
            },
            Self::Ready(update, _) => UpdateStage::Ready {
                version: version(update),
            },
            Self::Installing(version) => UpdateStage::Installing {
                version: version.clone(),
            },
        }
    }
}

/// When the app asked last.
#[derive(Clone, Copy)]
struct Asked {
    at: SystemTime,
    was_answered: bool,
}

#[derive(Default)]
struct Held {
    /// Cancelled when the user chooses another channel. A question that was asked before
    /// that ends without a word.
    channel_chosen: CancellationToken,
    checking: bool,
    asked: Option<Asked>,
    stage: Stage,
    problem: Option<UpdateProblem>,
    /// Whether this version is being replaced at this moment.
    is_replacing: bool,
    /// Whether the user wanted to close the app meanwhile.
    exit_waits: bool,
}

impl Held {
    fn is_installing(&self) -> bool {
        matches!(self.stage, Stage::Installing(_))
    }

    /// Go by what the channel says now, also when a version is being downloaded or is ready:
    /// one that it names no more was taken back.
    fn hear(&mut self, answer: Answer) {
        let is_same =
            answer.newest.as_ref().map(|newest| newest.version.as_str()) == self.stage.version();
        if self.stage.is_wanted() && (is_same || !answer.is_whole) || self.is_installing() {
            return;
        }
        self.stop_download();
        self.stage = answer.newest.map_or(Stage::None, Stage::Found);
        self.problem = None;
    }

    fn stop_download(&self) {
        if let Stage::Downloading(_, _, stop) = &self.stage {
            stop.cancel();
        }
    }
}

/// What the app knows of new versions, managed from the start.
pub struct Updates {
    /// `None` when this copy does not replace itself.
    source: Option<(Channels, &'static str)>,
    held: Mutex<Held>,
    /// Held while the window is told, so that what it hears last is how things are.
    telling: Mutex<()>,
    /// Whether everything was closed for an installer that takes over.
    left: AtomicBool,
    /// Where the app is installed, if not where it runs from.
    #[cfg(test)]
    installed_at: Option<std::path::PathBuf>,
}

impl Updates {
    /// What this copy of the app knows when it starts.
    #[must_use]
    pub fn new<R: Runtime>(app: &AppHandle<R>) -> Self {
        Self::from(Channels::of_app(app).zip(channel::package_of_this_copy()))
    }

    /// `source` is where new versions come from, and in which package.
    fn from(source: Option<(Channels, &'static str)>) -> Self {
        Self {
            source,
            held: Mutex::default(),
            telling: Mutex::default(),
            left: AtomicBool::new(false),
            #[cfg(test)]
            installed_at: None,
        }
    }

    /// Never held across an `.await`.
    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What is known of new versions.
#[must_use]
pub fn status<R: Runtime>(app: &AppHandle<R>) -> UpdateStatus {
    let updates = app.state::<Updates>();
    let settings = app.state::<SettingsStore>();
    let held = updates.held();
    UpdateStatus {
        replaces_itself: updates.source.is_some(),
        channel: settings.update_channel(),
        automatic: settings.updates_automatically(),
        checking: held.checking,
        answered: held.asked.is_some_and(|asked| asked.was_answered),
        stage: held.stage.public(),
        problem: held.problem,
    }
}

fn announce<R: Runtime>(app: &AppHandle<R>) {
    let updates = app.state::<Updates>();
    let _telling = updates
        .telling
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _ = UpdateStatusChanged(status(app)).emit(app);
}

/// Ask for new versions now and then, for as long as the app runs.
pub fn begin<R: Runtime>(app: &AppHandle<R>) {
    if app.state::<Updates>().source.is_none() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut look = tokio::time::interval(LOOK_INTERVAL);
        look.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            look.tick().await;
            check_if_due(&app).await;
        }
    });
}

/// Ask for new versions if the app does that by itself and it is time to.
pub async fn check_if_due<R: Runtime>(app: &AppHandle<R>) {
    let asked = app.state::<Updates>().held().asked;
    if app.state::<SettingsStore>().updates_automatically() && is_due(asked, SystemTime::now()) {
        check(app).await;
    }
}

fn is_due(asked: Option<Asked>, now: SystemTime) -> bool {
    let Some(asked) = asked else { return true };
    let pause = match asked.was_answered {
        true => PAUSE,
        false => PAUSE_AFTER_FAILURE,
    };
    // A clock that was set back does not say how long ago that was.
    now.duration_since(asked.at)
        .map_or(true, |since| since >= pause)
}

/// Ask for new versions. Does nothing while the app is asking already, or is being replaced.
pub async fn check<R: Runtime>(app: &AppHandle<R>) {
    let updates = app.state::<Updates>();
    let Some((channels, _)) = &updates.source else {
        return;
    };
    let channel_chosen = {
        let mut held = updates.held();
        if held.checking || held.is_installing() {
            return;
        }
        held.checking = true;
        if !held.stage.is_wanted() {
            held.problem = None;
        }
        held.channel_chosen.clone()
    };
    announce(app);
    let channel = app.state::<SettingsStore>().update_channel();
    let answer = tokio::select! {
        () = channel_chosen.cancelled() => return,
        answer = channels.newest(app, channel) => answer,
    };
    {
        let mut held = updates.held();
        if channel_chosen.is_cancelled() {
            return;
        }
        held.checking = false;
        held.asked = Some(Asked {
            at: SystemTime::now(),
            was_answered: answer.is_ok(),
        });
        match answer {
            Ok(answer) => held.hear(answer),
            // What became of the version the user has asked for says more.
            Err(_) if held.stage.is_wanted() => {}
            Err(problem) => held.problem = Some(problem),
        }
    }
    announce(app);
}

/// Download the version that was found. Does nothing if none was.
pub async fn download<R: Runtime>(app: &AppHandle<R>) {
    let updates = app.state::<Updates>();
    let Some((_, kind)) = updates.source else {
        return;
    };
    let stop = CancellationToken::new();
    let update = {
        let mut held = updates.held();
        let update = match std::mem::take(&mut held.stage) {
            Stage::Found(update) => update,
            other => {
                held.stage = other;
                return;
            }
        };
        held.stage = Stage::Downloading(update.clone(), None, stop.clone());
        held.problem = None;
        update
    };
    announce(app);
    let mut last = None;
    let arriving = channel::package(&update, kind, |percent| {
        if percent == last {
            return;
        }
        last = percent;
        {
            let mut held = updates.held();
            // It is stopped under the same lock, and what is shown by then is another one.
            if stop.is_cancelled() {
                return;
            }
            if let Stage::Downloading(_, shown, _) = &mut held.stage {
                *shown = percent;
            }
        }
        announce(app);
    });
    let package = tokio::select! {
        () = stop.cancelled() => return,
        package = arriving => package,
    };
    {
        let mut held = updates.held();
        if stop.is_cancelled() {
            return;
        }
        match package {
            Ok(package) => held.stage = Stage::Ready(update, package),
            Err(problem) => {
                held.stage = Stage::Found(update);
                held.problem = Some(problem);
            }
        }
    }
    announce(app);
}

/// What the app has to do after [`install`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum After {
    /// Go on: the version is not there, and the status says why.
    GoOn,
    /// Restart, with the new version in its place.
    Restart,
    /// Close, as the user wanted in the meantime.
    Exit,
}

/// Put the version that was downloaded in the place of this one, unless something is being
/// published or saved. Nothing of that begins from here on, until this has failed or the app
/// has ended. Blocks for as long as it takes, which may include a question of the system to
/// the user, so not to be called on the main thread.
///
/// On Windows it does not return when all goes well: the installer takes over.
pub fn install<R: Runtime>(app: &AppHandle<R>) -> After {
    let updates = app.state::<Updates>();
    // Without the data there is nothing to interrupt.
    let quiet = app
        .try_state::<AppState>()
        .map(|state| state.keep_quiet())
        .transpose();
    let taken = {
        let mut held = updates.held();
        match std::mem::take(&mut held.stage) {
            Stage::Ready(update, package) if quiet.is_ok() => {
                held.stage = Stage::Installing(update.version.clone());
                held.problem = None;
                held.is_replacing = true;
                Some((update, package))
            }
            other => {
                // Asked for twice, it is only this very update that keeps it quiet.
                if matches!(other, Stage::Ready(..)) {
                    held.problem = Some(UpdateProblem::Busy);
                }
                held.stage = other;
                None
            }
        }
    };
    announce(app);
    let Some((update, package)) = taken else {
        return After::GoOn;
    };
    let outcome = update.install(&package);
    let after = {
        let mut held = updates.held();
        held.is_replacing = false;
        let is_wanted = !std::mem::take(&mut held.exit_waits);
        // Where everything is closed for an installer that did not start, this version starts
        // anew.
        let is_over = outcome.is_ok() || updates.left.load(Ordering::Relaxed);
        if !is_over {
            held.stage = Stage::Ready(update, package);
            held.problem = Some(UpdateProblem::NotInstalled);
        }
        match (is_wanted, is_over) {
            (false, _) => After::Exit,
            (true, true) => After::Restart,
            (true, false) => After::GoOn,
        }
    };
    if let Err(err) = outcome {
        eprintln!("the new version was not installed: {err}");
    }
    if after == After::GoOn {
        announce(app);
    } else {
        // Nothing may begin in what is left of this process.
        std::mem::forget(quiet);
    }
    after
}

/// The user wants to close the app. Returns whether it has to stay for now: while it is being
/// replaced, there may be only half of it on the disk. [`install`] then says when it can go.
pub fn keeps_open<R: Runtime>(app: &AppHandle<R>) -> bool {
    let updates = app.state::<Updates>();
    let mut held = updates.held();
    held.exit_waits |= held.is_replacing;
    held.is_replacing
}

/// Take versions from another channel, and ask it for them. Not while a version is being
/// installed: that one is from the channel before.
///
/// # Errors
///
/// If the choice cannot be written down. Everything is then as it was.
pub fn choose_channel<R: Runtime>(
    app: &AppHandle<R>,
    channel: UpdateChannel,
) -> std::io::Result<()> {
    {
        let updates = app.state::<Updates>();
        let settings = app.state::<SettingsStore>();
        let mut held = updates.held();
        if channel == settings.update_channel() || held.is_installing() {
            return Ok(());
        }
        settings.set_update_channel(channel)?;
        held.channel_chosen.cancel();
        held.stop_download();
        *held = Held::default();
    }
    announce(app);
    let app = app.clone();
    tauri::async_runtime::spawn(async move { check(&app).await });
    Ok(())
}

/// Choose whether the app asks for new versions by itself.
///
/// # Errors
///
/// If the choice cannot be written down. Everything is then as it was.
pub fn set_automatic<R: Runtime>(app: &AppHandle<R>, automatic: bool) -> std::io::Result<()> {
    app.state::<SettingsStore>()
        .set_updates_automatically(automatic)?;
    announce(app);
    let app = app.clone();
    tauri::async_runtime::spawn(async move { check_if_due(&app).await });
    Ok(())
}
