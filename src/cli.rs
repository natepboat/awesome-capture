//! The command line. Results are one line of JSON on standard output.

use std::io::Read;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;

use serde_json::{Map, Value, json};

use crate::command::{self, Command, Kind, Stop, commands};
use crate::mcp;

pub fn main(arguments: impl Iterator<Item = String>) -> ExitCode {
    // Without this, Windows reports scaled coordinates on high-resolution screens.
    #[cfg(windows)]
    let _ = enigo::set_dpi_awareness();

    let arguments: Vec<String> = arguments.collect();
    let asks_help = arguments
        .iter()
        .any(|a| matches!(a.as_str(), "--help" | "-h" | "help"));
    match arguments.first().map(String::as_str) {
        None => {
            println!("{}", usage(None));
            ExitCode::from(2)
        }
        Some("--version") => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some(name) if asks_help => {
            println!("{}", usage(Some(name)));
            ExitCode::SUCCESS
        }
        Some("mcp") => match mcp::serve() {
            Ok(()) => ExitCode::SUCCESS,
            Err(problem) => {
                eprintln!("{problem}");
                ExitCode::FAILURE
            }
        },
        Some(name) => match read(name, &arguments[1..]) {
            Ok(given) => finish(run(name, given), 1),
            Err(problem) => finish(Err(problem), 2),
        },
    }
}

fn finish(result: Result<Map<String, Value>, String>, failure: u8) -> ExitCode {
    match result {
        Ok(facts) => {
            let mut line = Map::from_iter([("ok".into(), true.into())]);
            line.extend(facts);
            println!("{}", Value::from(line));
            ExitCode::SUCCESS
        }
        Err(problem) => {
            println!("{}", json!({"ok": false, "error": problem}));
            ExitCode::from(failure)
        }
    }
}

fn run(name: &str, given: Map<String, Value>) -> Result<Map<String, Value>, String> {
    let stop = Arc::new(Stop::default());
    if name == "record" && !given.contains_key("seconds") {
        eprintln!("Recording. Press Enter to stop.");
        let stop = stop.clone();
        thread::spawn(move || {
            // A line, or the end of the input.
            let _ = std::io::stdin().read_line(&mut String::new());
            stop.stop();
        });
    }
    command::run(name, given, &stop).map(|answer| answer.facts)
}

fn read(name: &str, arguments: &[String]) -> Result<Map<String, Value>, String> {
    let command = commands()
        .into_iter()
        .find(|command| command.name == name)
        .ok_or_else(|| format!("There is no command \"{name}\". See --help."))?;
    let mut given = Map::new();
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        let Some(option) = argument.strip_prefix("--") else {
            let takes_file = command.fields.iter().any(|field| field.name == "file");
            if !takes_file || given.contains_key("file") {
                return Err(format!("What is \"{argument}\" for? See {name} --help."));
            }
            given.insert("file".into(), argument.as_str().into());
            continue;
        };
        let field = command
            .fields
            .iter()
            .find(|field| option_of(field.name) == option)
            .ok_or_else(|| format!("\"{name}\" has no --{option}. See {name} --help."))?;
        let value = if field.kind == Kind::Switch {
            true.into()
        } else {
            let text = arguments
                .next()
                .ok_or_else(|| format!("--{option} needs a value."))?;
            value(field.kind, text).map_err(|problem| format!("--{option} {problem}"))?
        };
        given.insert(field.name.into(), value);
    }
    if matches!(name, "capture" | "edit" | "frames") && !given.contains_key("out") {
        return Err(format!("\"{name}\" needs --out."));
    }
    Ok(given)
}

fn option_of(name: &str) -> String {
    name.replace('_', "-")
}

fn value(kind: Kind, text: &str) -> Result<Value, String> {
    Ok(match kind {
        Kind::Number(..) => {
            let number: f64 = text.parse().map_err(|_| "has to be a number.")?;
            // Not a number that JSON knows.
            serde_json::Number::from_f64(number)
                .ok_or("has to be a number.")?
                .into()
        }
        Kind::Whole(..) => text
            .parse::<u32>()
            .map_err(|_| "has to be a whole number.")?
            .into(),
        Kind::Region => text
            .split(',')
            .map(|part| part.trim().parse::<u32>().map(Value::from))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| "has to be X,Y,WIDTH,HEIGHT.")?
            .into(),
        Kind::Drawings => {
            let text = match text {
                "-" => {
                    let mut input = String::new();
                    std::io::stdin()
                        .read_to_string(&mut input)
                        .map_err(|e| format!("could not be read: {e}"))?;
                    input
                }
                list if list.trim_start().starts_with('[') => list.into(),
                file => std::fs::read_to_string(Path::new(file))
                    .map_err(|e| format!("could not be read from {file}: {e}"))?,
            };
            // Some Windows programs put a mark in front of the text.
            let text = text.trim_start_matches('\u{feff}');
            serde_json::from_str(text).map_err(|e| format!("is not right: {e}"))?
        }
        Kind::Text | Kind::Path | Kind::Choice(_) | Kind::Switch => text.into(),
    })
}

fn usage(name: Option<&str>) -> String {
    let commands = commands();
    if let Some(command) = commands.iter().find(|c| Some(c.name) == name) {
        return explain(command);
    }
    let mut text =
        "Captures, records and edits without the app window. Prints one line of JSON.\n\n\
                    awesome-capture-cli COMMAND [OPTIONS]\n"
            .to_string();
    for command in &commands {
        text += &format!("\n  {:9}{}", command.name, command.about);
    }
    text += "\n  mcp      Lets an AI assistant use all of this, over the Model Context Protocol.";
    text + "\n\nawesome-capture-cli COMMAND --help lists the options of a command."
}

fn explain(command: &Command) -> String {
    let mut text = format!("{}\n", command.about);
    for field in &command.fields {
        let value = match field.kind {
            Kind::Switch => "",
            Kind::Text => " TEXT",
            Kind::Path => " PATH",
            Kind::Number(..) | Kind::Whole(..) => " NUMBER",
            Kind::Choice(names) => &format!(" {}", names.join("|")),
            Kind::Region => " X,Y,WIDTH,HEIGHT",
            Kind::Drawings => " FILE",
        };
        let name = if field.name == "file" {
            "FILE".into()
        } else {
            format!("--{}{value}", option_of(field.name))
        };
        text += &format!("\n  {name}\n      {}", field.about);
        if field.kind == Kind::Drawings {
            text += " A JSON file, the JSON itself, or - to read it from standard input.";
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(line: &str) -> Result<Value, String> {
        let words: Vec<String> = line.split_whitespace().map(String::from).collect();
        read(&words[0], &words[1..]).map(Value::from)
    }

    #[test]
    fn options_become_what_programs_would_send() {
        assert_eq!(
            line("capture --region 1,2,30,40 --scroll both --delay 0.5 --out a.png --watermark-at top").unwrap(),
            json!({"region": [1, 2, 30, 40], "scroll": "both", "delay": 0.5, "out": "a.png", "watermark_at": "top"})
        );
        assert_eq!(
            line("frames clip.mp4 --all --out here").unwrap(),
            json!({"file": "clip.mp4", "all": true, "out": "here"})
        );
        assert_eq!(
            line(r#"edit a.png --out b.png --drawings [{"shape":"line"}]"#).unwrap()["drawings"],
            json!([{"shape": "line"}])
        );
    }

    #[test]
    fn rejects_mistakes() {
        for wrong in [
            "fly",
            "capture",
            "capture a.png --out b.png",
            "capture --out",
            "capture --out a.png --region 1,2,x,4",
            "capture --out a.png --delay soon",
            "capture --out a.png --delay NaN",
            "capture --out a.png --what",
            "edit a.png b.png --out c.png",
            "edit a.png --out b.png --drawings [oops",
            "edit a.png --out b.png --drawings no-such-file.json",
        ] {
            assert!(line(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn every_option_is_explained() {
        for command in commands() {
            let text = usage(Some(command.name));
            for field in &command.fields {
                let option = format!("--{}", option_of(field.name));
                assert!(text.contains(&option) || field.name == "file", "{option}");
            }
        }
    }
}
