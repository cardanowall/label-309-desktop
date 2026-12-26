//! A page that somebody else wrote, as it is shown: its text and its looks, and nothing that
//! asks anybody for anything.
//!
//! Without that, the author could learn when and from where the page was opened. The policy
//! that it is served with and the sandbox it is shown in forbid most of it, but not that the
//! webview connects to a server the page names, ahead of a request that never comes: for a
//! `<link rel="preconnect">`, which can also be in a document inside of the page, or for an
//! `<a>` that is clicked.
//!
//! So what is shown is written anew. Of the page it has the elements and the attributes that
//! are listed here, and its text, in which nothing begins an element. Whatever a webview
//! makes of that, there is nothing else in it. That is why the page is only cut into its
//! tokens, and no tree is made of it as a webview would: such a tree can be made to grow far
//! beyond the page, and this is where the vault is open.

use std::cell::{Cell, RefCell};

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, Doctype, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use html5ever::Attribute;
use zeroize::Zeroizing;

/// The elements that only say how something looks or what it is.
#[rustfmt::skip]
const ELEMENTS: &[&str] = &[
    "a", "abbr", "acronym", "address", "article", "aside", "b", "bdi", "bdo", "big",
    "blockquote", "body", "br", "caption", "center", "cite", "code", "col", "colgroup", "data",
    "dd", "del", "details", "dfn", "dir", "div", "dl", "dt", "em", "figcaption", "figure",
    "font", "footer", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hgroup", "hr", "html", "i",
    "img", "ins", "kbd", "li", "main", "mark", "menu", "nav", "ol", "p", "pre", "q", "rb", "rp",
    "rt", "rtc", "ruby", "s", "samp", "section", "small", "span", "strike", "strong", "style",
    "sub", "summary", "sup", "table", "tbody", "td", "tfoot", "th", "thead", "time", "tr", "tt",
    "u", "ul", "var", "wbr",
];

/// The attributes that do so too, on any of these elements. What a style asks for, the policy
/// forbids.
#[rustfmt::skip]
const ATTRIBUTES: &[&str] = &[
    "align", "alt", "bgcolor", "border", "cellpadding", "cellspacing", "class", "color",
    "colspan", "dir", "face", "headers", "height", "hidden", "id", "lang", "nowrap", "open",
    "reversed", "rowspan", "scope", "size", "span", "start", "style", "title", "type", "valign",
    "value", "width",
];

/// `page` as it is shown.
///
/// It is on its way to the screen. The copies that are made of it meanwhile are not wiped.
pub fn shown(page: &[u8]) -> Zeroizing<Vec<u8>> {
    let page = String::from_utf8_lossy(page);
    let input = BufferQueue::default();
    input.push_back(StrTendril::from(&*page));
    let writer = Writer {
        written: RefCell::new(String::with_capacity(page.len())),
        text_is: Cell::new(TextIs::Shown),
        templates: Cell::new(0),
    };
    let tokenizer = Tokenizer::new(writer, TokenizerOpts::default());
    // It stops only for a script that is to run, and none is.
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    Zeroizing::new(tokenizer.sink.written.into_inner().into_bytes())
}

/// What the text that comes next is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TextIs {
    Shown,
    Style,
    /// A program, or what is there for a browser that has not the element.
    Dropped,
}

struct Writer {
    written: RefCell<String>,
    text_is: Cell<TextIs>,
    /// In how many templates it is. A page keeps those for its programs and shows nothing
    /// of them.
    templates: Cell<u32>,
}

impl TokenSink for Writer {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        match token {
            Token::TagToken(tag) => return self.tag(&tag),
            Token::CharacterTokens(text) => self.text(&text),
            // One without it is shown by the rules of old browsers.
            Token::DoctypeToken(Doctype { force_quirks, .. }) if !force_quirks => {
                self.written.borrow_mut().push_str("<!doctype html>");
            }
            Token::DoctypeToken(_)
            | Token::CommentToken(_)
            | Token::NullCharacterToken
            | Token::EOFToken
            | Token::ParseError(_) => {}
        }
        TokenSinkResult::Continue
    }
}

impl Writer {
    fn tag(&self, tag: &Tag) -> TokenSinkResult<()> {
        let name = &*tag.name;
        let written = &mut *self.written.borrow_mut();
        let templates = self.templates.get();
        if name == "template" {
            self.templates.set(match tag.kind {
                TagKind::StartTag => templates.saturating_add(1),
                TagKind::EndTag => templates.saturating_sub(1),
            });
        }
        let is_listed = templates == 0 && ELEMENTS.contains(&name);
        if tag.kind == TagKind::EndTag {
            self.text_is.set(TextIs::Shown);
            if is_listed {
                written.extend(["</", name, ">"]);
            }
            return TokenSinkResult::Continue;
        }
        if is_listed {
            written.extend(["<", name]);
            for attribute in tag.attrs.iter().filter(|one| is_kept(name, one)) {
                written.extend([" ", &*attribute.name.local, "=\""]);
                write_escaped(written, &attribute.value);
                written.push('"');
            }
            written.push('>');
        }
        // In these there are no elements, only text up to their end.
        let (text_is, kind) = match name {
            "style" => (TextIs::Style, RawKind::Rawtext),
            "script" => (TextIs::Dropped, RawKind::ScriptData),
            "iframe" | "noembed" | "noframes" => (TextIs::Dropped, RawKind::Rawtext),
            "title" => (TextIs::Dropped, RawKind::Rcdata),
            "textarea" => (TextIs::Shown, RawKind::Rcdata),
            "xmp" => (TextIs::Shown, RawKind::Rawtext),
            "plaintext" => return TokenSinkResult::Plaintext,
            _ => return TokenSinkResult::Continue,
        };
        self.text_is.set(text_is);
        TokenSinkResult::RawData(kind)
    }

    fn text(&self, text: &str) {
        if self.templates.get() > 0 {
            return;
        }
        let written = &mut *self.written.borrow_mut();
        match self.text_is.get() {
            TextIs::Shown => write_escaped(written, text),
            // Nothing in a style needs it, and without it nothing can begin an element, also
            // where a webview does not take this for a style.
            TextIs::Style => written.extend(text.split('<')),
            TextIs::Dropped => {}
        }
    }
}

fn is_kept(element: &str, attribute: &Attribute) -> bool {
    let name = &*attribute.name.local;
    // A picture that is in the page itself.
    let is_picture = || {
        let begins = attribute.value.get(..DATA.len());
        begins.is_some_and(|begins| begins.eq_ignore_ascii_case(DATA))
    };
    const DATA: &str = "data:";
    ATTRIBUTES.contains(&name) || (element == "img" && name == "src" && is_picture())
}

fn write_escaped(written: &mut String, text: &str) {
    for part in text.split_inclusive(['&', '<', '>', '"']) {
        let mut plain = part.chars();
        let escaped = match plain.next_back() {
            Some('&') => "&amp;",
            Some('<') => "&lt;",
            Some('>') => "&gt;",
            Some('"') => "&quot;",
            _ => {
                written.push_str(part);
                continue;
            }
        };
        written.extend([plain.as_str(), escaped]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(page: &str) -> String {
        String::from_utf8(shown(page.as_bytes()).to_vec()).unwrap()
    }

    #[test]
    fn a_page_keeps_its_text_and_its_looks() {
        for page in [
            "<!doctype html><html lang=\"en\"><body class=\"a\" style=\"color: red\">é &amp; b</body></html>",
            "<style>p > a { color: red }</style>",
            "<table width=\"9\"><tr><td colspan=\"2\">1 &lt; 2</td></tr></table>",
            "<img src=\"data:image/png;base64,AA==\" alt=\"A &quot;b&quot;\">",
        ] {
            assert_eq!(of(page), page);
        }
        assert_eq!(of("\u{feff}<P\nID=a>1<br/>2"), "<p id=\"a\">1<br>2");
        assert_eq!(of("<html><b>an old page"), "<html><b>an old page");
        assert_eq!(of("<textarea><b></textarea>c"), "&lt;b&gt;c");
        assert_eq!(shown(b"<p>\xff</p>").to_vec(), "<p>\u{fffd}</p>".as_bytes());
    }

    #[test]
    fn nothing_in_it_asks_anybody_for_anything() {
        for (page, is_shown_as) in [
            ("<link rel=preconnect href=//a.example>", ""),
            ("<LiNk/rel=preconnect href=//a.example>b", "b"),
            ("<a href=//a.example ping=//a.example>b</a>", "<a>b</a>"),
            (
                "<iframe srcdoc='<link rel=preconnect href=//a.example>'><p>b</iframe>c",
                "c",
            ),
            ("<img src=//a.example srcset=//a.example>", "<img>"),
            ("<img src=' data:,'>", "<img>"),
            ("<table background=//a.example>", "<table>"),
            ("<p onclick='b()'>c", "<p>c"),
            ("<script>'<p>'</script>b", "b"),
            ("<title><p></title>b", "b"),
            ("<meta http-equiv=refresh content='0;url=//a.example'>", ""),
            ("<base href=//a.example><form action=b><input value=c>", ""),
            ("<svg><image href=//a.example /><a href=b>c", "<a>c"),
            ("<!-- <p> --><?b?><![CDATA[b]]>c", "c"),
            ("<video src=b poster=c><object data=d>e", "e"),
        ] {
            assert_eq!(of(page), is_shown_as, "{page}");
        }
    }

    #[test]
    fn what_a_page_keeps_for_later_is_not_shown() {
        for (page, is_shown_as) in [
            ("a<template><p>b</p></template>c", "ac"),
            (
                "<template><template>a</template>b<style>c</style></template>d",
                "d",
            ),
            ("<template>a<textarea></template>b</textarea>c", ""),
            ("a</template>b", "ab"),
            ("a<template>b", "a"),
        ] {
            assert_eq!(of(page), is_shown_as, "{page}");
        }
    }

    #[test]
    fn nothing_begins_an_element_that_did_not_in_the_page() {
        for (page, is_shown_as) in [
            (
                "<style><link rel=preconnect></style >",
                "<style>link rel=preconnect></style>",
            ),
            ("<style>a</styleb></style>", "<style>a/styleb></style>"),
            ("&lt;link>", "&lt;link&gt;"),
            (
                "<p title='\"><link>'>",
                "<p title=\"&quot;&gt;&lt;link&gt;\">",
            ),
            ("<xmp><link></xmp>", "&lt;link&gt;"),
            (
                "<plaintext></plaintext><link>",
                "&lt;/plaintext&gt;&lt;link&gt;",
            ),
            ("<<link", "&lt;"),
            ("<svg><style><link>", "<style>link>"),
        ] {
            assert_eq!(of(page), is_shown_as, "{page}");
        }
    }

    #[test]
    fn a_page_cannot_make_more_of_itself_than_it_is() {
        // As a tree, each paragraph would have all of the others' elements in it once more.
        let elements: String = (0..2_000).map(|n| format!("<b id={n}>")).collect();
        let page = format!("{elements}{}", "<p>".repeat(20_000));
        assert!(of(&page).len() < 2 * page.len());
    }
}
