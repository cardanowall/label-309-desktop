#![forbid(unsafe_code)]
// Windows gives any other program a console: a second window beside that of the app, which ends
// the app when it is closed. Only a debug build has it, for what it prints. The one that a test
// drives has none either, as it is started by an installer too.
#![cfg_attr(
    any(not(debug_assertions), feature = "e2e"),
    windows_subsystem = "windows"
)]

fn main() {
    cardanowall_desktop_lib::run()
}
