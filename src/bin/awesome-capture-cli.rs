//! For programs, scripts and AI assistants. A program of its own, because on
//! Windows an app with a window cannot answer in a terminal.

fn main() -> std::process::ExitCode {
    awesome_capture::cli::main(std::env::args().skip(1))
}
