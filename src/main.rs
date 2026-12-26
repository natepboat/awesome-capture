#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::process::ExitCode;

const USAGE: &str = "\
awesome-capture         open the app
awesome-capture FILE    open a picture or video in the editor

Commands for programs and AI assistants: awesome-capture-cli --help";

fn main() -> ExitCode {
    let mut arguments = std::env::args_os().skip(1);
    let file = arguments.next();
    let is_option = |argument: &std::ffi::OsString| argument.to_string_lossy().starts_with("--");
    let result = if arguments.next().is_some() || file.as_ref().is_some_and(is_option) {
        Err(USAGE.into())
    } else {
        awesome_capture::app::run(file.map(Into::into))
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("{problem}");
            ExitCode::FAILURE
        }
    }
}
