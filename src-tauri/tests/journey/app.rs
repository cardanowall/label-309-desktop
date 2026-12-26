//! An app of the test: the real one, in a process and a folder of its own, with the test at
//! its window, its dialogs and its notifications (see `src/remote.rs`).

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::world::World;

/// How long anything the app does may take on a busy computer.
const PATIENCE: Duration = Duration::from_secs(30);

/// What the scripts of the test can use.
const HANDS: &str = r#"
const at = (id) => document.querySelector(`[data-testid="${id}"]`);
const text = (id) => at(id)?.textContent ?? null;
const click = (id) => {
  const it = at(id);
  if (it === null || it.disabled || it.ariaDisabled === 'true') return false;
  // A menu opens as the button goes down, everything else is clicked.
  it.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0 }));
  it.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, button: 0 }));
  it.click();
  return true;
};
const type = (id, value) => {
  const it = at(id);
  if (it === null || it.disabled || it.readOnly) return false;
  const own = it instanceof HTMLTextAreaElement ? HTMLTextAreaElement : HTMLInputElement;
  it.focus();
  Object.getOwnPropertyDescriptor(own.prototype, 'value').set.call(it, value);
  it.dispatchEvent(new Event('input', { bubbles: true }));
  return true;
};
"#;

pub struct App {
    name: &'static str,
    process: Child,
    /// None once it was told to end.
    orders: Option<ChildStdin>,
    answers: Receiver<(u64, Value)>,
    next: AtomicU64,
    folder: PathBuf,
}

impl App {
    /// Start the app that keeps its files in `folder`. The `name` is for what is printed
    /// when something goes wrong.
    pub fn start(name: &'static str, folder: &Path, world: &World) -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_cardanowall-desktop"))
            .env("CW_E2E_FOLDER", folder)
            .env("CW_E2E_PUBLIC_SERVERS", world.public_servers())
            // Nothing the system does for a program is to land in the user's own folders.
            .env("HOME", folder)
            .env("CFFIXED_USER_HOME", folder)
            .env("XDG_CACHE_HOME", folder.join(".cache"))
            .env("XDG_CONFIG_HOME", folder.join(".config"))
            .env("XDG_DATA_HOME", folder.join(".local/share"))
            .env("XDG_STATE_HOME", folder.join(".local/state"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("the app starts");
        let output = BufReader::new(process.stdout.take().expect("its output"));
        let (tell, answers) = channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                // Others may print, too.
                let Ok(answer) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let id = answer["id"].as_u64().expect("an answer has a number");
                if tell.send((id, answer["value"].clone())).is_err() {
                    break;
                }
            }
        });
        let app = Self {
            name,
            orders: process.stdin.take(),
            process,
            answers,
            next: AtomicU64::new(1),
            folder: folder.to_path_buf(),
        };
        app.until("the app is there", "at('app-sidebar') !== null");
        app
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    fn order(&self, order: &Value) {
        let mut orders = self.orders.as_ref().expect("it was not told to end");
        writeln!(orders, "{order}").expect("the app takes orders");
    }

    fn ask(&self, mut order: Value) -> Value {
        let what = order["do"].to_string();
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        order["id"] = id.into();
        self.order(&order);
        loop {
            let (of, value) = self
                .answers
                .recv_timeout(PATIENCE)
                .unwrap_or_else(|_| panic!("{} does not answer {what}", self.name));
            if of == id {
                return value;
            }
        }
    }

    /// What `script` comes to in the window.
    pub fn run(&self, script: &str) -> Value {
        // A value goes through as text: not every system passes on all of them.
        let script =
            format!("(() => {{ {HANDS}\n return JSON.stringify(({script}) ?? null); }})()");
        match self.ask(json!({ "do": "run", "script": script })) {
            Value::String(value) => serde_json::from_str(&value).expect("JSON"),
            // The page is not there yet.
            _ => Value::Null,
        }
    }

    /// Repeat `script` until it comes to something, and return that. If it never does, it is
    /// said for `what` the test waited, and what the window has, but nothing in it that can
    /// be a key.
    pub fn until(&self, what: &str, script: &str) -> Value {
        let begun = Instant::now();
        loop {
            let value = self.run(script);
            if !matches!(value, Value::Null | Value::Bool(false)) {
                return value;
            }
            if begun.elapsed() > PATIENCE {
                let shown = self.run("document.body.innerText");
                let shown = shown.as_str().unwrap_or_default();
                let words = shown.split(char::is_whitespace).filter(|it| it.len() < 24);
                let words = words.collect::<Vec<_>>().join(" ");
                panic!("{}: not until now: {what}\nThe window: {words}", self.name);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn click(&self, id: &str) {
        self.until(
            &format!("a click on {id}"),
            &format!("click({})", json!(id)),
        );
    }

    pub fn fill(&self, id: &str, value: &str) {
        let script = format!("type({}, {})", json!(id), json!(value));
        self.until(&format!("something typed in {id}"), &script);
    }

    /// Go to a screen by the sidebar.
    pub fn go_to(&self, screen: &str) {
        let script = format!("(document.querySelector('[data-route={screen}]')?.click(), true)");
        self.run(&script);
    }

    /// The text of an element, once it is there.
    pub fn text(&self, id: &str) -> String {
        let text = self.until(id, &format!("text({})", json!(id)));
        text.as_str().expect("a text").to_string()
    }

    /// Answer the next dialog that asks for files, or for a place for one.
    pub fn choose(&self, path: &Path) {
        self.order(&json!({ "do": "choose", "paths": [path] }));
    }

    /// Confirm what the next dialog asks.
    pub fn confirm(&self) {
        self.order(&json!({ "do": "confirm", "answer": true }));
    }

    /// Whether opened documents are served with the policy that keeps them in.
    pub fn keep_the_policy(&self, is_kept: bool) {
        self.order(&json!({ "do": "policy", "is_kept": is_kept }));
    }

    /// The transactions the user was notified of, one for each notification.
    pub fn notified_of(&self) -> Vec<Value> {
        let told = self.ask(json!({ "do": "told" }));
        let notifications = told["notifications"].as_array().expect("a list");
        let of = |one: &Value| one["tx_hash"].clone();
        notifications.iter().map(of).collect()
    }

    /// Wait until the icon of the app has this number.
    pub fn until_badge(&self, count: u64) {
        let begun = Instant::now();
        loop {
            let badge = self.ask(json!({ "do": "told" }))["badge"].as_u64();
            if badge == Some(count) {
                return;
            }
            assert!(
                begun.elapsed() < PATIENCE,
                "{}: the icon has {badge:?} and not {count}",
                self.name
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The document that the window was given to show last.
    pub fn document(&self) -> String {
        let document = self.ask(json!({ "do": "document" }));
        document.as_str().expect("a text").to_string()
    }

    /// End the app as the user does, and wait until it has.
    pub fn quit(mut self) {
        let status = self.end().expect("the app ends by itself");
        assert!(status.success(), "the app ended with {status}");
    }

    /// Tell it to end. None if it does not in time.
    fn end(&mut self) -> Option<ExitStatus> {
        drop(self.orders.take());
        let begun = Instant::now();
        while begun.elapsed() < PATIENCE {
            if let Some(status) = self.process.try_wait().expect("the app is a process") {
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }
}

/// No app outlives the test, whose folder it works in.
impl Drop for App {
    fn drop(&mut self) {
        if self.end().is_none() {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}
