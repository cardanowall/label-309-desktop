//! The whole way of a new version, from a channel on this machine to its installation.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use minisign::{KeyAlgorithm, KeyPair};
use tauri::test::{mock_builder, mock_context, noop_assets, MockRuntime};
use tauri::App;
use tempfile::TempDir;

use super::channel::{Source, MAX_PACKAGE_BYTES, USER_AGENT};
use super::*;

/// The version of the app the tests run.
const THIS: &str = "1.2.0";

/// The package the app came in.
const KIND: &str = "macos.app.tar.gz";

/// What a server on this machine has, by path. A path it does not have is a 404.
type Files = Arc<Mutex<HashMap<String, Vec<u8>>>>;
type Heads = Arc<Mutex<Vec<String>>>;

struct World {
    app: App<MockRuntime>,
    files: Files,
    /// The heads of the requests to the server.
    asked: Heads,
    address: String,
    stable: KeyPair,
    beta: KeyPair,
    folder: TempDir,
    /// Where the app is installed.
    program: PathBuf,
}

fn base64(text: impl AsRef<[u8]>) -> String {
    base64::engine::general_purpose::STANDARD.encode(text)
}

/// Serves `files`, and says of the path `/endless` that it is larger than any package. The
/// path `/slow` is never answered.
fn serve(files: Files, asked: Heads) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut head = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                std::io::BufRead::read_line(&mut head, &mut request).unwrap();
            }
            let path = request.split(' ').nth(1).unwrap().to_string();
            asked.lock().unwrap().push(request);
            if path == "/slow" {
                std::mem::forget(stream);
                continue;
            }
            let file = files.lock().unwrap().get(&path).cloned();
            let (status, length) = match &file {
                _ if path == "/endless" => (200, MAX_PACKAGE_BYTES + 1),
                Some(file) => (200, file.len() as u64),
                None => (404, 0),
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status} Answer\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(file.as_deref().unwrap_or(&[0; 1024]));
        }
    });
    address
}

/// A key of the kind the release process has.
fn key() -> KeyPair {
    KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap()
}

/// How the release process calls a package.
fn name_of(version: &str, kind: &str) -> String {
    format!("cardanowall-desktop-{version}-{kind}")
}

/// The signature of `package` with this name, as `version` or as no version at all.
fn signature(key: &KeyPair, package: &[u8], name: &str, version: Option<&str>) -> String {
    let version = version.map(|version| format!("\tversion:{version}"));
    let comment = format!("timestamp:1\tfile:{name}{}", version.unwrap_or_default());
    let signed = minisign::sign(None, &key.sk, package, Some(&comment), None).unwrap();
    base64(signed.to_string())
}

fn manifest(version: &str, address: &str, path: &str, signature: &str) -> Vec<u8> {
    let os = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        std::env::consts::OS
    };
    let platform = format!("{os}-{}", std::env::consts::ARCH);
    serde_json::to_vec(&serde_json::json!({
        "version": version,
        "platforms": {
            platform: { "url": format!("{address}{path}"), "signature": signature },
        },
    }))
    .unwrap()
}

impl World {
    fn new() -> Self {
        let files = Files::default();
        let asked = Heads::default();
        let address = serve(Arc::clone(&files), Arc::clone(&asked));
        let (stable, beta) = (key(), key());
        let source = |name: &str, key: &KeyPair| Source {
            endpoint: format!("{address}/{name}.json").parse().unwrap(),
            pubkey: base64(key.pk.to_box().unwrap().to_string()),
        };
        let channels = Channels {
            stable: source("stable", &stable),
            beta: source("beta", &beta),
        };
        let folder = TempDir::new().unwrap();
        let program = installed(folder.path());

        let mut context = mock_context(noop_assets());
        context.package_info_mut().version = THIS.parse().unwrap();
        // As it is in the configuration of the app.
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        context
            .config_mut()
            .plugins
            .0
            .insert("updater".to_string(), config["plugins"]["updater"].clone());
        let app = mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(context)
            .unwrap();
        crate::with_events(tauri_specta::Builder::<MockRuntime>::new())
            .mount_events(&app)
            .unwrap();
        app.manage(SettingsStore::new(folder.path()));
        app.manage(Updates {
            installed_at: Some(program.clone()),
            ..Updates::from(Some((channels, KIND)))
        });
        Self {
            app,
            files,
            asked,
            address,
            stable,
            beta,
            folder,
            program,
        }
    }

    fn handle(&self) -> &AppHandle<MockRuntime> {
        self.app.handle()
    }

    fn put(&self, path: &str, bytes: Vec<u8>) {
        self.files.lock().unwrap().insert(path.to_string(), bytes);
    }

    /// Have `channel` offer `package` as `version`, signed with `key` as `signed_as`.
    fn offer(
        &self,
        channel: &str,
        version: &str,
        package: &[u8],
        key: &KeyPair,
        signed_as: Option<&str>,
    ) {
        let path = format!("/{channel}-package");
        self.put(&path, package.to_vec());
        let signature = signature(key, package, &name_of(version, KIND), signed_as);
        self.put(
            &format!("/{channel}.json"),
            manifest(version, &self.address, &path, &signature),
        );
    }

    fn offer_genuine(&self, version: &str, package: &[u8]) {
        self.offer("stable", version, package, &self.stable, Some(version));
    }

    /// Have the stable channel say that the package of `version` is at another path.
    fn move_package(&self, version: &str, path: &str) {
        let name = name_of(version, KIND);
        let signature = signature(&self.stable, b"the package", &name, Some(version));
        self.put(
            "/stable.json",
            manifest(version, &self.address, path, &signature),
        );
    }

    fn check(&self) -> UpdateStatus {
        tauri::async_runtime::block_on(check(self.handle()));
        status(self.handle())
    }

    fn check_and_download(&self) -> UpdateStatus {
        self.check();
        tauri::async_runtime::block_on(download(self.handle()));
        status(self.handle())
    }

    /// Wait for a check that somebody else began.
    fn until_found(&self, version: &str) {
        let limit = std::time::Instant::now() + Duration::from_secs(10);
        while status(self.handle()).stage != found(version) {
            assert!(std::time::Instant::now() < limit, "{version} was not found");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn take_beta(&self) {
        self.app
            .state::<SettingsStore>()
            .set_update_channel(UpdateChannel::Beta)
            .unwrap();
    }
}

fn found(version: &str) -> UpdateStage {
    UpdateStage::Found {
        version: version.to_string(),
    }
}

fn ready(version: &str) -> UpdateStage {
    UpdateStage::Ready {
        version: version.to_string(),
    }
}

/// An installed app in `folder`, and its program.
fn installed(folder: &Path) -> PathBuf {
    let program = folder.join("The App.app/Contents/MacOS/the-app");
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    std::fs::write(&program, "this version").unwrap();
    program
}

/// A package of macOS with an app whose program is `program`.
#[cfg(target_os = "macos")]
fn package_of(program: &str) -> Vec<u8> {
    let folder = TempDir::new().unwrap();
    let built = folder.path().join("The App.app/Contents/MacOS/the-app");
    std::fs::create_dir_all(built.parent().unwrap()).unwrap();
    std::fs::write(&built, program).unwrap();
    let packed = std::process::Command::new("tar")
        .args(["-czf", "-", "-C"])
        .arg(folder.path())
        .arg("The App.app")
        // Without the attributes of the files, which the system would add as files of their
        // own, beside the app.
        .env("COPYFILE_DISABLE", "1")
        .output()
        .unwrap();
    assert!(packed.status.success());
    packed.stdout
}

/// What the release process puts there before the first version of a channel.
#[test]
fn a_channel_without_a_version_offers_nothing_and_is_no_problem() {
    let world = World::new();
    world.take_beta();
    let empty = br#"{ "version": "0.0.0", "platforms": {} }"#;
    world.put("/stable.json", empty.to_vec());
    world.put("/beta.json", empty.to_vec());
    let status = world.check();
    assert_eq!(status.stage, UpdateStage::None);
    assert!(status.answered && status.problem.is_none());
}

#[test]
fn a_newer_version_is_found_and_downloaded() {
    let world = World::new();
    world.offer_genuine("1.3.0", b"the package");
    let status = world.check();
    assert_eq!(status.stage, found("1.3.0"));
    assert!(status.answered && !status.checking && status.problem.is_none());

    assert_eq!(world.check_and_download().stage, ready("1.3.0"));
}

#[test]
fn the_same_and_an_older_version_are_nothing_new() {
    let world = World::new();
    for version in [THIS, "1.1.9", "1.2.0-beta.4"] {
        world.offer_genuine(version, b"the package");
        let status = world.check();
        assert_eq!(status.stage, UpdateStage::None, "{version}");
        assert!(status.answered);
    }
}

/// Everything that whoever serves the files can do with them. None of it is kept.
#[test]
fn a_package_that_is_not_what_it_says_is_refused() {
    let refused = |prepare: &dyn Fn(&World)| {
        let world = World::new();
        prepare(&world);
        let status = world.check_and_download();
        assert_eq!(status.problem, Some(UpdateProblem::Refused));
        // It can be tried again: the next time the right one may be there.
        assert_eq!(status.stage, found("1.3.0"));
        assert_eq!(install(world.handle()), After::GoOn);
        assert_eq!(std::fs::read(&world.program).unwrap(), b"this version");
    };
    // Other bytes than the ones that were signed.
    refused(&|world| {
        world.offer_genuine("1.3.0", b"the package");
        world.put("/stable-package", b"another package".to_vec());
    });
    // Signed by somebody else.
    refused(&|world| {
        world.offer("stable", "1.3.0", b"the package", &key(), Some("1.3.0"));
    });
    // A genuine old version that is given out as a new one.
    refused(&|world| {
        world.offer(
            "stable",
            "1.3.0",
            b"the package",
            &world.stable,
            Some("1.1.0"),
        );
    });
    // Signed without saying which version it is.
    refused(&|world| {
        world.offer("stable", "1.3.0", b"the package", &world.stable, None);
    });
    // A trial version, which its key signs, in the channel of the finished ones.
    refused(&|world| {
        world.offer(
            "stable",
            "1.3.0",
            b"the package",
            &world.beta,
            Some("1.3.0"),
        );
    });
    // Without end.
    refused(&|world| {
        world.offer_genuine("1.3.0", b"the package");
        world.move_package("1.3.0", "/endless");
    });
    // The genuine package of this version for another system.
    refused(&|world| {
        let name = name_of("1.3.0", "linux-arm64.AppImage");
        let signature = signature(&world.stable, b"the package", &name, Some("1.3.0"));
        world.put("/stable-package", b"the package".to_vec());
        world.put(
            "/stable.json",
            manifest("1.3.0", &world.address, "/stable-package", &signature),
        );
    });
}

/// The first line of a signature is not signed, and can say anything.
#[test]
fn the_name_of_a_package_is_the_one_that_was_signed() {
    let world = World::new();
    let name = |kind| name_of("1.3.0", kind);
    let genuine = signature(
        &world.stable,
        b"the package",
        &name("linux-arm64.AppImage"),
        Some("1.3.0"),
    );
    let decoder = base64::engine::general_purpose::STANDARD;
    let text = String::from_utf8(decoder.decode(genuine).unwrap()).unwrap();
    let (_, signed) = text.split_once('\n').unwrap();
    let forged = format!("trusted comment: file:{}\n{signed}", name(KIND));
    world.put("/stable-package", b"the package".to_vec());
    world.put(
        "/stable.json",
        manifest("1.3.0", &world.address, "/stable-package", &base64(forged)),
    );
    let status = world.check_and_download();
    assert_eq!(status.stage, found("1.3.0"));
    assert_eq!(status.problem, Some(UpdateProblem::Refused));
}

/// Whoever serves the channel can write into it whatever they like, and what is shown of it
/// is shown before anything is known to be genuine.
#[test]
fn nothing_but_a_version_is_shown_as_one() {
    let world = World::new();
    for version in ["1.3.0-call.0800.12345", "1.3.0+call-0800-12345"] {
        world.offer_genuine(version, b"the package");
        assert_eq!(world.check().stage, UpdateStage::None, "{version}");
    }
}

#[test]
fn the_server_hears_nothing_of_the_user() {
    let world = World::new();
    world.offer_genuine("1.3.0", b"the package");
    world.check_and_download();
    let asked = world.asked.lock().unwrap();
    assert_eq!(asked.len(), 2);
    for request in &*asked {
        let mut names: Vec<&str> = request
            .lines()
            .skip(1)
            .filter_map(|line| line.split(':').next())
            .filter(|name| !name.is_empty())
            .collect();
        names.sort_unstable();
        assert_eq!(names, ["accept", "host", "user-agent"]);
        assert!(!request.contains(THIS), "{request}");
        assert!(request.contains(&format!("user-agent: {USER_AGENT}\r\n")));
    }
}

#[test]
fn a_version_that_was_taken_back_is_not_installed() {
    let world = World::new();
    world.offer_genuine("1.4.0", b"a bad one");
    assert_eq!(world.check_and_download().stage, ready("1.4.0"));
    // It is still the newest one, or nobody knows.
    assert_eq!(world.check().stage, ready("1.4.0"));
    world.put("/stable.json", b"not a manifest".to_vec());
    let status = world.check();
    assert_eq!((status.stage, status.problem), (ready("1.4.0"), None));

    world.offer_genuine("1.3.0", b"the one before");
    assert_eq!(world.check().stage, found("1.3.0"));
    assert_eq!(install(world.handle()), After::GoOn);

    assert_eq!(world.check_and_download().stage, ready("1.3.0"));
    world.offer_genuine(THIS, b"this one");
    assert_eq!(world.check().stage, UpdateStage::None);
}

#[test]
fn the_download_of_a_version_that_was_taken_back_ends() {
    let world = World::new();
    world.offer_genuine("1.4.0", b"a bad one");
    world.move_package("1.4.0", "/slow");
    world.check();
    let app = world.handle().clone();
    let download = std::thread::spawn(move || {
        tauri::async_runtime::block_on(download(&app));
    });
    let is_downloading = || {
        let stage = status(world.handle()).stage;
        matches!(stage, UpdateStage::Downloading { .. })
    };
    while !is_downloading() {
        std::thread::yield_now();
    }
    world.offer_genuine("1.3.0", b"the one before");
    assert_eq!(world.check().stage, found("1.3.0"));
    download.join().unwrap();
    assert_eq!(status(world.handle()).stage, found("1.3.0"));
}

/// Neither channel can hide what the other has, also not by its silence.
#[test]
fn a_silent_channel_does_not_take_back_what_was_downloaded() {
    let world = World::new();
    world.take_beta();
    let trial = "1.4.0-beta.1";
    world.offer("beta", trial, b"trial", &world.beta, Some(trial));
    world.offer_genuine("1.3.0", b"finished");
    assert_eq!(world.check_and_download().stage, ready(trial));
    world.put("/beta.json", b"not a manifest".to_vec());
    assert_eq!(world.check().stage, ready(trial));
}

#[test]
fn trial_versions_are_for_those_who_chose_them() {
    let world = World::new();
    world.offer_genuine("1.3.0", b"finished");
    world.offer(
        "beta",
        "1.4.0-beta.1",
        b"trial",
        &world.beta,
        Some("1.4.0-beta.1"),
    );
    assert_eq!(world.check().stage, found("1.3.0"));

    world.take_beta();
    assert_eq!(world.check_and_download().stage, ready("1.4.0-beta.1"));
}

#[test]
fn who_takes_trial_versions_gets_a_finished_one_that_is_newer() {
    let world = World::new();
    world.take_beta();
    world.offer(
        "beta",
        "1.4.0-beta.1",
        b"trial",
        &world.beta,
        Some("1.4.0-beta.1"),
    );
    world.offer_genuine("1.4.0", b"finished");
    assert_eq!(world.check_and_download().stage, ready("1.4.0"));
}

#[test]
fn one_channel_that_does_not_answer_does_not_hide_the_other() {
    let world = World::new();
    world.take_beta();
    // Neither answers.
    let status = world.check();
    assert_eq!(status.problem, Some(UpdateProblem::Unreachable));
    assert!(!status.answered);

    world.offer(
        "beta",
        "1.4.0-beta.1",
        b"trial",
        &world.beta,
        Some("1.4.0-beta.1"),
    );
    let status = world.check();
    assert_eq!(status.stage, found("1.4.0-beta.1"));
    assert_eq!(status.problem, None);
}

#[test]
fn what_was_found_stays_when_the_next_question_has_no_answer() {
    let world = World::new();
    world.offer_genuine("1.3.0", b"the package");
    world.check();
    world.put("/stable.json", b"not a manifest".to_vec());
    let status = world.check();
    assert_eq!(status.stage, found("1.3.0"));
    assert_eq!(status.problem, Some(UpdateProblem::Unreachable));
}

#[test]
fn another_channel_forgets_what_the_one_before_had() {
    let world = World::new();
    world.offer_genuine("1.3.0", b"the package");
    world.offer("beta", "1.1.0", b"trial", &world.beta, Some("1.1.0"));
    assert_eq!(world.check_and_download().stage, ready("1.3.0"));

    choose_channel(world.handle(), UpdateChannel::Beta).unwrap();
    assert!(!matches!(
        status(world.handle()).stage,
        UpdateStage::Ready { .. }
    ));
    world.until_found("1.3.0");
    assert_eq!(status(world.handle()).channel, UpdateChannel::Beta);
}

#[test]
fn the_app_asks_by_itself_only_if_it_may() {
    let world = World::new();
    world.offer_genuine("1.3.0", b"the package");
    let look = || tauri::async_runtime::block_on(check_if_due(world.handle()));

    let settings = world.app.state::<SettingsStore>();
    settings.set_updates_automatically(false).unwrap();
    look();
    assert_eq!(status(world.handle()).stage, UpdateStage::None);
    assert!(!status(world.handle()).automatic);

    set_automatic(world.handle(), true).unwrap();
    world.until_found("1.3.0");

    // Not again so soon.
    world.offer_genuine("1.4.0", b"the package");
    look();
    assert_eq!(status(world.handle()).stage, found("1.3.0"));
}

#[test]
fn the_app_asks_again_after_a_day_or_an_hour_without_an_answer() {
    let now = SystemTime::now();
    let asked = |ago: Duration, was_answered| {
        let at = now - ago;
        is_due(Some(Asked { at, was_answered }), now)
    };
    let hours = |hours: u64| Duration::from_secs(hours * 60 * 60);
    assert!(is_due(None, now));
    assert!(!asked(hours(23), true));
    assert!(asked(hours(24), true));
    assert!(!asked(Duration::from_secs(59 * 60), false));
    assert!(asked(hours(1), false));
    // The clock was set back.
    let at = now + hours(100);
    let was_answered = true;
    assert!(is_due(Some(Asked { at, was_answered }), now));
}

#[test]
fn a_copy_that_does_not_replace_itself_asks_nobody() {
    let world = World::new();
    world.offer_genuine("1.3.0", b"the package");
    let app = mock_builder().build(mock_context(noop_assets())).unwrap();
    app.manage(SettingsStore::new(world.folder.path()));
    // As the app makes it: this program is in no package.
    app.manage(Updates::new(app.handle()));
    tauri::async_runtime::block_on(check_if_due(app.handle()));
    tauri::async_runtime::block_on(check(app.handle()));
    let status = status(app.handle());
    assert!(!status.replaces_itself && !status.answered);
    assert_eq!(status.problem, None);
}

#[test]
fn a_publication_that_is_being_sent_is_not_interrupted() {
    let world = World::new();
    world.offer_genuine("1.3.0", b"the package");
    world.check_and_download();
    let (_dir, state) = crate::state::testing::app_state();
    let publication = state.publishes().begin("one", || Ok::<_, ()>(())).unwrap();
    world.app.manage(state);

    assert_eq!(install(world.handle()), After::GoOn);
    let refused = status(world.handle());
    assert_eq!(refused.problem, Some(UpdateProblem::Busy));
    assert_eq!(refused.stage, ready("1.3.0"));
    assert_eq!(std::fs::read(&world.program).unwrap(), b"this version");
    drop(publication);
}

#[cfg(target_os = "macos")]
#[test]
fn the_new_version_takes_the_place_of_this_one() {
    let world = World::new();
    world.offer_genuine("1.3.0", &package_of("the new version"));
    assert_eq!(world.check_and_download().stage, ready("1.3.0"));
    let (_dir, state) = crate::state::testing::app_state();
    world.app.manage(state);
    assert_eq!(install(world.handle()), After::Restart);
    assert_eq!(std::fs::read(&world.program).unwrap(), b"the new version");
    // Nothing is begun that the restart would interrupt.
    let state = world.app.state::<AppState>();
    assert!(state.refuse_if_quiet().is_err());
}

#[cfg(target_os = "macos")]
#[test]
fn a_package_that_cannot_be_installed_leaves_this_version_in_place() {
    let world = World::new();
    // Signed, and no archive.
    world.offer_genuine("1.3.0", b"the package");
    world.check_and_download();
    let (_dir, state) = crate::state::testing::app_state();
    world.app.manage(state);
    assert_eq!(install(world.handle()), After::GoOn);
    let state = world.app.state::<AppState>();
    assert!(state.refuse_if_quiet().is_ok());
    let status = status(world.handle());
    assert_eq!(status.problem, Some(UpdateProblem::NotInstalled));
    assert_eq!(status.stage, ready("1.3.0"));
    assert_eq!(std::fs::read(&world.program).unwrap(), b"this version");
}

/// The window may ask twice, and the second time it is this very update that is under way.
#[test]
fn a_second_request_to_install_changes_nothing() {
    let world = World::new();
    let (_dir, state) = crate::state::testing::app_state();
    world.app.manage(state);
    world.offer_genuine("1.3.0", b"the package");
    world.check_and_download();
    let updates = world.app.state::<Updates>();
    let ready = std::mem::replace(
        &mut updates.held().stage,
        Stage::Installing("1.3.0".to_string()),
    );
    let quiet = world.app.state::<AppState>().keep_quiet().unwrap();
    assert_eq!(install(world.handle()), After::GoOn);
    let during = status(world.handle());
    assert!(matches!(during.stage, UpdateStage::Installing { .. }));
    assert_eq!(during.problem, None);

    // Something else that keeps it quiet is worth a word.
    updates.held().stage = ready;
    assert_eq!(install(world.handle()), After::GoOn);
    let refused = status(world.handle());
    assert_eq!(refused.problem, Some(UpdateProblem::Busy));
    drop(quiet);
}

/// Closing the app then would leave half of it.
#[test]
fn the_app_stays_open_while_it_is_replaced_and_closes_after_that() {
    let world = World::new();
    assert!(!keeps_open(world.handle()));
    world.offer_genuine("1.3.0", b"the package");
    world.check_and_download();
    let updates = world.app.state::<Updates>();
    updates.held().is_replacing = true;
    assert!(keeps_open(world.handle()));
    assert_ne!(install(world.handle()), After::GoOn);
    assert!(!keeps_open(world.handle()));
}
