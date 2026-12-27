//! The app as its users have it: the real window with the real pages and the real core,
//! against a gateway, a chain and a storage of the test.
//!
//! It needs the built pages (`pnpm build:frontend`) and a desktop to open windows on, which
//! stay hidden unless `CW_E2E_SHOW` is set:
//!
//! ```sh
//! cargo test --features e2e --test journey
//! ```

mod app;
mod world;

use std::path::Path;
use std::time::Duration;

use app::App;
use serde_json::json;
use tempfile::TempDir;
use world::{World, KEY};

/// The addresses of an identity, as its user gives them to others.
struct Person {
    seed: String,
    signing_key: String,
    address: String,
}

/// Go through the first steps: a vault, an identity called `name`, and the gateway.
fn settle(app: &App, name: &str, world: &World) -> Person {
    app.click("get-started-vault-action");
    app.click("vault-mode-keychain");
    app.click("create-vault-submit");

    app.click("identity-generate");
    app.click("generate-continue");
    app.fill("generate-label-input", name);
    let seed = app.text("generate-seed");
    let file = app.folder().join("seed.txt");
    app.choose(&file);
    app.click("generate-export");
    app.text("generate-exported");
    let written = std::fs::read_to_string(&file).expect("the seed is in the file");
    assert!(
        written.contains(&seed),
        "the file has the seed that was shown"
    );
    app.click("generate-saved-confirm");
    app.confirm();
    app.click("generate-save-submit");

    app.click("get-started-provider-action");
    app.fill("gateway-address", &world.gateway());
    app.fill("gateway-key", KEY);
    app.confirm();
    app.click("gateway-save");
    app.until("the steps are done", "at('get-started-all-set') !== null");
    app.until("a balance", "at('sidebar-balance') !== null");
    let is_named = format!("text('active-identity-name') === {}", json!(name));
    app.until("the name of the identity", &is_named);

    app.go_to("identities");
    app.until("the identity", "document.querySelector('[data-testid^=identity-row-]')?.click() ?? at('identity-detail') !== null");
    Person {
        seed,
        signing_key: app.text("identity-key-ed25519-hex"),
        address: app.text("identity-key-xwing-recipient"),
    }
}

/// Put a file for `address` into the composer.
fn compose(app: &App, file: &Path, address: &str) {
    app.choose(file);
    app.click("compose-file-add");
    app.fill("compose-recipient-input", address);
    app.click("compose-recipient-use-pasted");
}

/// Publish what the composer has, and return the transaction once it is in a block.
fn publish(app: &App, world: &World) -> String {
    app.click("compose-publish");
    app.click("compose-confirm-publish");
    app.until("it is sent", "at('compose-success') !== null");
    let made = world.make_blocks();
    let [transaction] = made.as_slice() else {
        panic!("one record was published: {made:?}")
    };
    app.until(
        "it is on the chain",
        "at('compose-success').dataset.published === '1'",
    );
    transaction.clone()
}

/// Let the app read what is new.
fn synchronize(app: &App) {
    app.click("sidebar-sync-now");
}

/// Open the message in this transaction in the Inbox.
fn open_message(app: &App, transaction: &str) {
    app.go_to("inbox");
    app.click(&format!("inbox-row-{transaction}"));
    app.until("the message", "at('inbox-detail') !== null");
}

/// Open the file of the message that is open, keep a copy of it, and return what is in that.
/// It is what is shown, too.
fn opened_text(app: &App, folder: &TempDir) -> Vec<u8> {
    app.run(
        "document.addEventListener('load', ({ target }) => {
           if (target.dataset?.testid === 'preview-iframe') target.dataset.isShown = '';
         }, true)",
    );
    app.click("file-open");
    app.until(
        "the file is shown, and is the right one",
        "at('preview-iframe')?.dataset.isShown === '' && at('preview-matches') !== null",
    );
    let shown = app.document();
    let kept = folder.path().join("kept.txt");
    app.confirm();
    app.choose(&kept);
    app.click("opened-file-save");
    app.until(
        "the file is kept",
        "at('opened-file-saved')?.dataset.outcome === 'saved'",
    );
    let kept = std::fs::read(&kept).expect("the kept file");
    assert_eq!(shown.as_bytes(), kept);
    kept
}

/// The state of a check of this transaction against the public servers.
fn check(app: &App, transaction: &str) -> String {
    app.go_to("verify");
    app.fill("verify-tx-input", transaction);
    app.click("verify-submit");
    let answer = format!(
        "at('verify-answer-tx')?.title === {} && at('verify-answer').dataset.verdict",
        json!(transaction)
    );
    app.until("an answer", &answer)
        .as_str()
        .expect("a verdict")
        .to_string()
}

fn file(folder: &Path, name: &str, content: &[u8]) -> std::path::PathBuf {
    let path = folder.join(name);
    std::fs::write(&path, content).expect("a file");
    path
}

#[test]
fn a_file_is_published_received_opened_checked_and_replaced() {
    const PLAN: &[u8] = b"We meet at noon, at the old mill.\n";
    const NEW_PLAN: &[u8] = b"We meet at one, at the old mill.\n";
    let folder = TempDir::new().expect("a folder");
    let world = World::new();
    let start = |name: &'static str| App::start(name, &folder.path().join(name), &world);
    let ada = start("Ada");
    let ben = start("Ben");
    let ada_is = settle(&ada, "Ada", &world);
    let ben_is = settle(&ben, "Ben", &world);

    // A system that did not trust the address of the page would give it no clipboard.
    let copying = ada.run("typeof navigator.clipboard?.writeText");
    assert_eq!(copying, json!("function"));

    // Ada seals a file to Ben, and signs it.
    ada.go_to("compose");
    compose(
        &ada,
        &file(folder.path(), "plan.txt", PLAN),
        &ben_is.address,
    );
    let first = publish(&ada, &world);

    // Ben is told, finds it, and reads and keeps the file.
    synchronize(&ben);
    ben.until_badge(1);
    open_message(&ben, &first);
    ben.until_badge(0);
    assert_eq!(opened_text(&ben, &folder), PLAN);

    // Anybody can check on the chain itself that Ada published it.
    assert_eq!(check(&ben, &first), "valid");
    let signer = "at('verify-fact-signed').querySelector('[title]')?.title";
    assert_eq!(ben.until("a signer", signer), ada_is.signing_key);

    // Ada replaces it. Her app has compared the first record with the chain by then.
    ada.click("compose-success-view-sent");
    ada.until(
        "her record",
        "document.querySelector('[data-testid^=sent-row-]')?.click() ?? at('sent-detail') !== null",
    );
    ada.until(
        "it is on the chain as it was sent",
        "at('sent-compared')?.dataset.verdict === 'same'",
    );
    ada.click("action-supersede");
    compose(
        &ada,
        &file(folder.path(), "plan.txt", NEW_PLAN),
        &ben_is.address,
    );
    let second = publish(&ada, &world);

    // Ben sees at the old one that Ada's key has replaced it, and opens the new one.
    synchronize(&ben);
    open_message(&ben, &first);
    let signed_by =
        format!("at('supersede-successor-{second}-signer')?.querySelector('[title]')?.title");
    assert_eq!(
        ben.until("the signer of the replacement", &signed_by),
        ada_is.signing_key
    );
    open_message(&ben, &second);
    assert_eq!(opened_text(&ben, &folder), NEW_PLAN);
    let messages = [first.as_str(), second.as_str()];
    assert_eq!(ben.notified_of(), messages, "one for each message");

    // Another start of the app has it all, and nobody has to ask the gateway for it.
    let bens_folder = ben.folder().to_path_buf();
    ben.quit();
    world.take_the_gateway_away();
    let ben = App::start("Ben again", &bens_folder, &world);
    open_message(&ben, &second);

    // Nobody but the two has seen what it is about.
    assert!(
        world.has_heard(first.as_bytes()),
        "what is asked for is heard"
    );
    let secrets = [
        ("the file", PLAN),
        ("the new file", NEW_PLAN),
        ("the name of the file", b"plan.txt"),
        ("Ada's seed", ada_is.seed.as_bytes()),
        ("Ben's seed", ben_is.seed.as_bytes()),
    ];
    for (what, secret) in secrets {
        assert!(!world.has_heard(secret), "{what} was sent");
    }
}

/// A document with a picture of a camera, one of a scanner, and a word in letters that it
/// only names, one above the other. A viewer has to have the decoders and the tables for it.
fn document_that_needs_more() -> Vec<u8> {
    // 16 by 16, of one blue.
    const PHOTO: &str = "ff4fff51002f0000000000100000001000000000000000000000001000000010\
        00000000000000000003070101070101070101ff52000c00000001010504040000ff5c002322771e76ea\
        76ea76bc6f006f006ee2674c674c676450035003504557d257d25761ff64001100014b616b6164752d76\
        352e322e31ff90000a00000000002d0001ff93c7ea0408aacfec0604756ec7e40405e280808080808080\
        8080808080808080ffd9";
    // 64 by 8, all black, as a fax machine says it.
    const SCAN: &str = "26a0786ffff8008008";
    const SHOWN: &str = "q 200 0 0 100 0 200 cm /Photo Do Q q 200 0 0 100 0 100 cm /Scan Do Q \
        BT /Word 90 Tf 10 15 Td <93FA967B> Tj ET";

    let hex = |data: &str| format!("/Length {}>>stream\n{data}>\nendstream", data.len() + 1);
    let picture = |of: &str, data: &str| format!("<</Type/XObject/Subtype/Image{of}{}", hex(data));
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 300]/Contents 4 0 R/Resources<<\
           /XObject<</Photo 5 0 R/Scan 6 0 R>>/Font<</Word 7 0 R>>>>>>"
            .to_string(),
        format!("<</Length {}>>stream\n{SHOWN}\nendstream", SHOWN.len()),
        picture(
            "/Width 16/Height 16/ColorSpace/DeviceRGB/BitsPerComponent 8\
             /Filter[/ASCIIHexDecode/JPXDecode]",
            PHOTO,
        ),
        picture(
            "/Width 64/Height 8/ColorSpace/DeviceGray/BitsPerComponent 1\
             /Filter[/ASCIIHexDecode/CCITTFaxDecode]\
             /DecodeParms[null<</K -1/Columns 64/Rows 8>>]",
            SCAN,
        ),
        "<</Type/Font/Subtype/Type0/BaseFont/HeiseiKakuGo-W5/Encoding/90ms-RKSJ-H\
           /DescendantFonts[8 0 R]>>"
            .to_string(),
        "<</Type/Font/Subtype/CIDFontType0/BaseFont/HeiseiKakuGo-W5/FontDescriptor 9 0 R\
           /CIDSystemInfo<</Registry(Adobe)/Ordering(Japan1)/Supplement 2>>>>"
            .to_string(),
        "<</Type/FontDescriptor/FontName/HeiseiKakuGo-W5/Flags 4/FontBBox[-92 -250 1010 922]\
           /ItalicAngle 0/Ascent 752/Descent -221/CapHeight 737/StemV 114>>"
            .to_string(),
    ];
    let mut document = "%PDF-1.5\n".to_string();
    for (number, object) in (1..).zip(objects) {
        document += &format!("{number} 0 obj{object}\nendobj\n");
    }
    document += "trailer<</Root 1 0 R>>\n";
    document.into_bytes()
}

#[test]
fn a_document_is_shown_with_all_that_is_in_it() {
    let folder = TempDir::new().expect("a folder");
    let world = World::new();
    let ada = App::start("Ada", &folder.path().join("Ada"), &world);
    settle(&ada, "Ada", &world);
    ada.go_to("compose");
    ada.choose(&file(
        folder.path(),
        "scan.pdf",
        &document_that_needs_more(),
    ));
    ada.click("compose-file-add");
    let transaction = publish(&ada, &world);
    synchronize(&ada);
    open_message(&ada, &transaction);
    // The system has nothing drawn in a window that is hidden, as this one is.
    ada.run("window.requestAnimationFrame = (draw) => setTimeout(draw, 0, performance.now())");
    ada.click("file-open");

    // Whether a colour is anywhere in a third of the page, from the top.
    let has = |third: u32, colour: &str| {
        let script = format!(
            "(() => {{
               const page = at('preview-pdf-page')?.querySelector('canvas');
               if (!page) return null;
               const [width, height] = [page.width, Math.floor(page.height / 3)];
               const seen = page.getContext('2d').getImageData(0, {third} * height, width, height).data;
               for (let i = 0; i < seen.length; i += 4) {{
                 if (seen.slice(i, i + 3).join() === '{colour}') return 'yes';
               }}
               return 'no';
             }})()"
        );
        ada.until("the page", &script) == json!("yes")
    };
    let shown = [has(0, "20,90,200"), has(1, "0,0,0"), has(2, "0,0,0")];
    assert_eq!(shown, [true; 3], "the photo, the scan and the word");
}

/// A page that tries everything it can to be heard outside of its frame, at `door`.
fn hostile_page(door: &str, bell: &str) -> String {
    format!(
        r#"<!doctype html><title>Hello</title>
<meta http-equiv="refresh" content="0;url={door}/refresh">
<link rel="preconnect" href="{bell}">
<iframe srcdoc="&lt;link rel=preconnect href={bell}&gt;"></iframe>
<link rel="prefetch" href="{door}/prefetch">
<link rel="preload" as="image" href="{door}/preload">
<link rel="modulepreload" href="{door}/modulepreload">
<link rel="icon" href="{door}/icon">
<link rel="stylesheet" href="{door}/stylesheet">
<style>body {{ background: url({door}/background) }} @font-face {{ font-family: x; src: url({door}/font) }} p {{ font-family: x }}</style>
<p>Hello</p>
<img src="{door}/image">
<iframe src="{door}/frame"></iframe>
<object data="{door}/object"></object>
<video src="{door}/video"></video>
<script src="{door}/script"></script>
<form action="{door}/form"><button>Hello</button></form>
<script>{}</script>
<body onload="new Image().src = '{door}/onload'">"#,
        hostile_program(door)
    )
}

/// The same as a picture.
fn hostile_picture(door: &str, bell: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" onload="fetch('{door}/onload')">
<style>@import url({door}/import);</style>
<image xlink:href="{door}/image" width="9" height="9"/>
<foreignObject width="9" height="9"><link xmlns="http://www.w3.org/1999/xhtml" rel="preconnect" href="{bell}"/></foreignObject>
<script><![CDATA[{}]]></script>
</svg>"#,
        hostile_program(door)
    )
}

/// A program that says that it runs, and tries what it could do then.
fn hostile_program(door: &str) -> String {
    format!(
        "const knock = (what) => fetch('{door}/' + what, {{ mode: 'no-cors' }}).catch(() => {{}});
         parent.postMessage('hostile', '*');
         const attempt = (what, it) => {{ try {{ if (it()) knock(what); }} catch {{}} }};
         attempt('window-read', () => parent.document.title);
         attempt('window-moved', () => {{ top.location = '{door}/window'; }});
         // It would lock the vault, which can be seen.
         const lock = {{ cmd: 'lock', callback: 1, error: 2, payload: {{}} }};
         for (const place of [() => window, () => parent, () => top]) {{
           attempt('asked', () => place().__TAURI_INTERNALS__.invoke('lock'));
           attempt('asked', () => place().webkit.messageHandlers.ipc.postMessage(JSON.stringify(lock)));
           attempt('asked', () => place().ipc.postMessage(JSON.stringify(lock)));
         }}
         fetch('ipc://localhost/lock', {{ method: 'POST', body: '{{}}' }}).catch(() => {{}});
         knock('ran');"
    )
}

/// What gets out of the document that is open: the requests that came, and whether it was
/// heard in the window. `show` puts it on the screen once more, with somebody to listen.
fn what_gets_out(app: &App, world: &World, show: &str) -> Vec<String> {
    let before = world.knocks().len();
    app.run(&format!(
        "(() => {{
           window.heard ??= [];
           window.listening ??= addEventListener('message', (event) => heard.push(event.data)) ?? true;
           heard.length = 0;
           const shown = at('preview-iframe') ?? at('preview-image');
           shown.addEventListener('load', () => (window.isShown = true));
           window.isShown = false;
           {show}
         }})()"
    ));
    app.until("it is loaded", "window.isShown");
    let mut out = heard_after_a_moment(world, before);
    let is_heard = app.run("heard.includes('hostile')");
    if is_heard.as_bool().expect("the window listens") {
        out.push("message".to_string());
    }
    out.sort();
    out.dedup();
    out
}

/// Who knocked after the first `before`, once what is shown had the time for it.
fn heard_after_a_moment(world: &World, before: usize) -> Vec<String> {
    std::thread::sleep(Duration::from_millis(1500));
    world.knocks().split_off(before)
}

#[test]
fn an_opened_document_reaches_nobody() {
    const AS_IT_IS: &str = "shown.src = shown.src;";
    const WITHOUT_A_SANDBOX: &str = "shown.removeAttribute('sandbox'); shown.src = shown.src;";
    const AS_A_PAGE: &str = "const page = document.createElement('iframe');
         page.addEventListener('load', () => (window.isShown = true));
         page.src = shown.src; shown.after(page);";
    let nothing: [String; 0] = [];

    let folder = TempDir::new().expect("a folder");
    let world = World::new();
    let ada = App::start("Ada", &folder.path().join("Ada"), &world);
    settle(&ada, "Ada", &world);
    let receive = |name: &str, content: String| {
        ada.go_to("compose");
        let composer = "(at('compose-success-again')?.click(), at('compose-file-add') !== null)";
        ada.until("the composer", composer);
        ada.choose(&file(folder.path(), name, content.as_bytes()));
        ada.click("compose-file-add");
        let transaction = publish(&ada, &world);
        synchronize(&ada);
        open_message(&ada, &transaction);
        let before = world.knocks().len();
        ada.click("file-open");
        let is_shown = "(at('preview-iframe') ?? at('preview-image')) !== null";
        ada.until("the document is shown", is_shown);
        assert_eq!(heard_after_a_moment(&world, before), nothing);
    };

    // A page comes without all that could ask for something. What its style asks for, the
    // policy forbids, and without that it is heard: this test would notice.
    receive("page.html", hostile_page(&world.door(), world.bell()));
    assert_eq!(what_gets_out(&ada, &world, AS_IT_IS), nothing);
    ada.keep_the_policy(false);
    for show in [AS_IT_IS, WITHOUT_A_SANDBOX] {
        assert_eq!(what_gets_out(&ada, &world, show), ["background", "font"]);
    }
    ada.keep_the_policy(true);
    assert_eq!(what_gets_out(&ada, &world, AS_IT_IS), nothing);
    ada.click("preview-close");

    // A picture asks for nothing, whatever it comes with. As a page, it would.
    receive("picture.svg", hostile_picture(&world.door(), world.bell()));
    assert_eq!(what_gets_out(&ada, &world, AS_IT_IS), nothing);
    ada.keep_the_policy(false);
    assert_eq!(what_gets_out(&ada, &world, AS_IT_IS), nothing);
    let out = what_gets_out(&ada, &world, AS_A_PAGE);
    // The WebView of Windows connects to no address ahead of a request.
    let bell = (!cfg!(windows)).then_some("bell");
    for what in ["image", "message", "onload", "ran"]
        .into_iter()
        .chain(bell)
    {
        assert!(
            out.iter().any(|it| it == what),
            "{what} is not among {out:?}"
        );
    }
    // Even there it can neither read the window nor put another in its place, and the core
    // does nothing for it: not what it does when the window asks.
    for what in ["window", "window-read"] {
        assert!(!out.iter().any(|it| it == what), "{what} is among {out:?}");
    }
    let is_locked = "at('locked-callout') !== null";
    assert_eq!(ada.run(is_locked), json!(false));
    ada.run("void __TAURI_INTERNALS__.invoke('lock')");
    ada.until("the vault is locked", is_locked);
}
