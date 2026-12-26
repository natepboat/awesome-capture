//! A server for AI assistants, over the Model Context Protocol: one JSON
//! message per line on standard input and output.
//!
//! Up to 2025, a connection began with `initialize`. Since 2026-07-28 every
//! request carries its version instead. Both kinds of client are served.

use std::collections::HashSet;
use std::io::{self, BufRead, Write};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, RgbaImage};
use serde_json::{Map, Value, json};

use crate::command::{self, Answer, Field, Filming, Kind, Stop, commands};
use crate::{drawing, export};

const NEW: &str = "2026-07-28";
/// Newest first.
const WITH_HANDSHAKE: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
/// Longest side of the pictures that the assistant looks at. Larger ones cost
/// more without showing more.
const LOOK: u32 = 1568;

const INSTRUCTIONS: &str = "\
Captures, records and annotates this computer's screen. The screen can show private things: \
capture only what the user asked for, and prefer a region over the whole screen. \
To mark something, capture to a file, look at the returned picture, then call edit with drawings. \
Returned pictures may be reduced: divide positions in them by \"shown_at\" to get full-size pixels. \
To look closely at a large picture, call edit with a region and no out.";

/// Serves until the input ends.
pub fn serve() -> Result<(), String> {
    let shared = Arc::new(Shared::default());
    let (send, messages) = channel();
    let reading = shared.clone();
    thread::spawn(move || {
        let mut input = io::stdin().lock();
        let mut line = Vec::new();
        while input.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            if !line.trim_ascii().is_empty() {
                let message = serde_json::from_slice::<Value>(&line).ok();
                // Has to get through while a command runs.
                match message.as_ref().and_then(cancelled) {
                    Some(id) => reading.cancel(id),
                    None if send.send(message).is_err() => break,
                    None => {}
                }
            }
            line.clear();
        }
        reading.close();
    });
    let mut server = Server {
        shared,
        filming: None,
    };
    for message in messages {
        if let Some(answer) = server.handle(message) {
            let mut output = io::stdout().lock();
            writeln!(output, "{answer}")
                .and_then(|()| output.flush())
                .map_err(|e| e.to_string())?;
        }
    }
    // The assistant is gone, but what was recorded so far is kept.
    if let Some(filming) = server.filming.take() {
        filming.stop();
        filming.finish()?;
    }
    Ok(())
}

fn cancelled(message: &Value) -> Option<Value> {
    (message["method"] == "notifications/cancelled").then(|| message["params"]["requestId"].clone())
}

/// What the reading thread and the working thread both need.
#[derive(Default)]
struct Shared {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    running: Option<(Value, Arc<Stop>)>,
    /// Requests that nobody waits for any more.
    unwanted: HashSet<String>,
    closed: bool,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn cancel(&self, id: Value) {
        let mut state = self.state();
        if let Some((running, stop)) = &state.running
            && *running == id
        {
            stop.stop();
        }
        state.unwanted.insert(id.to_string());
    }

    fn close(&self) {
        let mut state = self.state();
        state.closed = true;
        if let Some((_, stop)) = &state.running {
            stop.stop();
        }
    }

    /// Nothing if the request is no longer wanted.
    fn begin(&self, id: &Value) -> Option<Arc<Stop>> {
        let mut state = self.state();
        if state.closed || state.unwanted.remove(&id.to_string()) {
            return None;
        }
        let stop = Arc::new(Stop::default());
        state.running = Some((id.clone(), stop.clone()));
        Some(stop)
    }

    /// Whether the answer is still wanted.
    fn end(&self, id: &Value) -> bool {
        let mut state = self.state();
        state.running = None;
        !state.unwanted.remove(&id.to_string())
    }
}

struct Server {
    shared: Arc<Shared>,
    filming: Option<Filming>,
}

struct Refusal {
    code: i32,
    message: String,
    data: Option<Value>,
}

impl Refusal {
    fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }
}

impl Server {
    /// The answer to a message, if it gets one. `None` stands for a line that
    /// was not JSON.
    fn handle(&mut self, message: Option<Value>) -> Option<Value> {
        let Some(message) = message else {
            let refusal = Refusal::new(-32700, "That was not JSON.");
            return Some(reply(&Value::Null, Err(refusal)));
        };
        let id = &message["id"];
        let Some(method) = message["method"].as_str() else {
            // Answers to questions that this server never asks need nothing.
            let is_answer = message.get("result").or(message.get("error")).is_some();
            return (!is_answer).then(|| {
                reply(
                    &Value::Null,
                    Err(Refusal::new(-32600, "That was no request.")),
                )
            });
        };
        if id.is_null() {
            return None;
        }
        let stop = self.shared.begin(id)?;
        let mut result = self.answer(method, &message["params"], &stop);
        if let Ok(result) = &mut result
            && !message["params"]["_meta"][VERSION].is_null()
        {
            result["resultType"] = "complete".into();
            result["_meta"] = json!({"io.modelcontextprotocol/serverInfo": about_server()});
        }
        self.shared.end(id).then(|| reply(id, result))
    }

    fn answer(&mut self, method: &str, params: &Value, stop: &Stop) -> Result<Value, Refusal> {
        if method == "initialize" {
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            let version = WITH_HANDSHAKE
                .into_iter()
                .find(|&version| version == asked)
                .unwrap_or(WITH_HANDSHAKE[0]);
            return Ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": about_server(),
                "instructions": INSTRUCTIONS,
            }));
        }
        check_version(method, &params["_meta"])?;
        match method {
            "server/discover" => Ok(json!({
                "supportedVersions": [NEW],
                "capabilities": {"tools": {}},
                "instructions": INSTRUCTIONS,
                "ttlMs": 3_600_000,
                "cacheScope": "public",
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({
                "tools": tools(),
                "ttlMs": 3_600_000,
                "cacheScope": "public",
            })),
            "tools/call" => self.call(params, stop),
            _ => Err(Refusal::new(-32601, format!("Unknown method: {method}"))),
        }
    }

    fn call(&mut self, params: &Value, stop: &Stop) -> Result<Value, Refusal> {
        let name = params["name"].as_str().unwrap_or_default();
        let given = match &params["arguments"] {
            Value::Object(given) => given.clone(),
            Value::Null => Map::new(),
            _ => return Err(Refusal::new(-32602, "The arguments have to be an object.")),
        };
        let result = match name {
            "stop_recording" => self.stop_recording(),
            "record" if self.filming.is_some() => {
                Err("A recording is already running. Call stop_recording first.".into())
            }
            "record" if !given.contains_key("seconds") => command::start_recording(given, stop)
                .map(|filming| {
                    self.filming = Some(filming);
                    let next = "Recording now. Call stop_recording to end and save it.";
                    let facts = Map::from_iter([("recording".into(), next.into())]);
                    Answer {
                        facts,
                        picture: None,
                    }
                }),
            _ if commands().iter().any(|command| command.name == name) => {
                command::run(name, given, stop)
            }
            _ => return Err(Refusal::new(-32602, format!("Unknown tool: {name}"))),
        };
        let shown = result.and_then(|answer| content(answer).map_err(|e| e.to_string()));
        Ok(match shown {
            Ok(content) => json!({"content": content, "isError": false}),
            Err(problem) => {
                json!({"content": [{"type": "text", "text": problem}], "isError": true})
            }
        })
    }

    fn stop_recording(&mut self) -> Result<Answer, String> {
        let filming = self.filming.take().ok_or("No recording is running.")?;
        filming.stop();
        filming.finish()
    }
}

/// Requests of the new kind say which version they follow.
fn check_version(method: &str, meta: &Value) -> Result<(), Refusal> {
    let version = &meta[VERSION];
    if version.is_null() {
        // The old kind, which has no such method.
        return if method == "server/discover" {
            Err(Refusal::new(-32602, format!("_meta needs {VERSION}")))
        } else {
            Ok(())
        };
    }
    if version != NEW {
        return Err(Refusal {
            data: Some(json!({"supported": [NEW], "requested": version})),
            ..Refusal::new(-32022, "Unsupported protocol version")
        });
    }
    if !meta[CAPABILITIES].is_object() {
        return Err(Refusal::new(-32602, format!("_meta needs {CAPABILITIES}")));
    }
    Ok(())
}

fn about_server() -> Value {
    json!({
        "name": "awesome-capture",
        "title": "Awesome Capture",
        "version": env!("CARGO_PKG_VERSION"),
    })
}

fn reply(id: &Value, result: Result<Value, Refusal>) -> Value {
    match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(Refusal {
            code,
            message,
            data,
        }) => {
            let mut error = json!({"code": code, "message": message});
            if let Some(data) = data {
                error["data"] = data;
            }
            json!({"jsonrpc": "2.0", "id": id, "error": error})
        }
    }
}

fn tools() -> Vec<Value> {
    let mut tools: Vec<Value> = commands()
        .iter()
        .map(|command| {
            let properties: Map<_, _> = command
                .fields
                .iter()
                .map(|field| (field.name.to_string(), schema(field)))
                .collect();
            let needed: Vec<_> = command.fields.iter().filter(|f| f.needed).collect();
            let mut about = command.about.to_string();
            match command.name {
                "capture" | "edit" => {
                    about += " Shows you the picture. Leave out \"out\" to look without saving.";
                }
                "frames" => about += " With \"at\", shows you the picture.",
                "record" => {
                    about += " Without \"seconds\", returns at once, so that you can do things \
                              while it records. Then call stop_recording.";
                }
                _ => {}
            }
            json!({
                "name": command.name,
                "description": about,
                "inputSchema": {
                    "type": "object",
                    "properties": properties,
                    "required": needed.iter().map(|f| f.name).collect::<Vec<_>>(),
                    "additionalProperties": false,
                },
                "annotations": {
                    "readOnlyHint": command.name == "info",
                    "openWorldHint": false,
                },
            })
        })
        .collect();
    tools.push(json!({
        "name": "stop_recording",
        "description": "Ends the recording that was started without \"seconds\", and saves it.",
        "inputSchema": {"type": "object", "additionalProperties": false},
        "annotations": {"readOnlyHint": false, "openWorldHint": false},
    }));
    tools
}

fn schema(field: &Field) -> Value {
    let mut schema = match field.kind {
        Kind::Text | Kind::Path => json!({"type": "string"}),
        Kind::Number(from, to) => json!({"type": "number", "minimum": from, "maximum": to}),
        Kind::Whole(from, to) => json!({"type": "integer", "minimum": from, "maximum": to}),
        Kind::Switch => json!({"type": "boolean"}),
        Kind::Choice(names) => json!({"type": "string", "enum": names}),
        Kind::Region => json!({
            "type": "array", "items": {"type": "integer", "minimum": 0},
            "minItems": 4, "maxItems": 4,
        }),
        Kind::Drawings => json!({"type": "array", "items": drawing::schema()}),
    };
    schema["description"] = field.about.into();
    schema
}

/// The facts as text, and the picture small enough to look at.
fn content(answer: Answer) -> Result<Vec<Value>, image::ImageError> {
    let Answer { mut facts, picture } = answer;
    let mut shown = None;
    if let Some(picture) = picture {
        let small = export::shrink_to_fit(&picture, LOOK);
        let scale = f64::from(small.width()) / f64::from(picture.width());
        facts.insert("shown_at".into(), ((scale * 1e4).round() / 1e4).into());
        let data = base64(&jpeg(&small)?);
        shown = Some(json!({"type": "image", "data": data, "mimeType": "image/jpeg"}));
    }
    let text = json!({"type": "text", "text": Value::from(facts).to_string()});
    Ok([text].into_iter().chain(shown).collect())
}

fn jpeg(image: &RgbaImage) -> Result<Vec<u8>, image::ImageError> {
    let mut bytes = Vec::new();
    DynamicImage::ImageRgba8(image.clone())
        .to_rgb8()
        .write_with_encoder(JpegEncoder::new_with_quality(&mut bytes, 85))?;
    Ok(bytes)
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for part in bytes.chunks(3) {
        let byte = |i: usize| u32::from(part.get(i).copied().unwrap_or(0));
        let all = byte(0) << 16 | byte(1) << 8 | byte(2);
        for digit in 0..4 {
            text.push(if digit > part.len() {
                '='
            } else {
                char::from(DIGITS[(all >> (18 - 6 * digit)) as usize & 63])
            });
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> Server {
        Server {
            shared: Arc::default(),
            filming: None,
        }
    }

    fn ask(server: &mut Server, method: &str, params: Value) -> Value {
        let message = json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params});
        let answer = server.handle(Some(message)).unwrap();
        assert_eq!(
            (&answer["jsonrpc"], &answer["id"]),
            (&json!("2.0"), &json!(7))
        );
        answer
    }

    #[test]
    fn older_assistants_shake_hands() {
        let server = &mut server();
        for (asked, given) in [
            ("2025-06-18", "2025-06-18"),
            ("1999-01-01", "2025-11-25"),
            (NEW, "2025-11-25"),
        ] {
            let answer = ask(server, "initialize", json!({"protocolVersion": asked}));
            assert_eq!(answer["result"]["protocolVersion"], given);
        }
        let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        assert_eq!(server.handle(Some(ready)), None);
        assert!(ask(server, "tools/list", Value::Null)["result"]["tools"].is_array());
        // How the newest ones find out that this is not the old kind.
        let probe = ask(server, "server/discover", Value::Null);
        assert_eq!(probe["error"]["code"], -32602);
    }

    #[test]
    fn newer_assistants_send_their_version_along() {
        let server = &mut server();
        let meta = |version: &str| json!({"_meta": {VERSION: version, CAPABILITIES: {}}});
        let found = ask(server, "server/discover", meta(NEW));
        assert_eq!(found["result"]["supportedVersions"], json!([NEW]));
        assert_eq!(found["result"]["resultType"], "complete");
        let refused = ask(server, "tools/list", meta("2030-01-01"));
        assert_eq!(refused["error"]["code"], -32022);
        assert_eq!(refused["error"]["data"]["supported"], json!([NEW]));
        let incomplete = json!({"_meta": {VERSION: NEW}});
        assert_eq!(
            ask(server, "tools/list", incomplete)["error"]["code"],
            -32602
        );
    }

    #[test]
    fn every_tool_is_described() {
        let answer = ask(&mut server(), "tools/list", Value::Null);
        let tools = answer["result"]["tools"].as_array().unwrap().clone();
        let names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            [
                "info",
                "capture",
                "record",
                "edit",
                "frames",
                "stop_recording"
            ]
        );
        for tool in &tools {
            assert_eq!(tool["inputSchema"]["type"], "object");
        }
        assert_eq!(tools[2]["inputSchema"]["required"], json!(["out"]));
    }

    #[test]
    fn a_picture_is_shown_and_mistakes_are_told() {
        let server = &mut server();
        let file = std::env::temp_dir().join(format!("awesome-mcp-{}.png", std::process::id()));
        RgbaImage::new(3136, 40).save(&file).unwrap();
        let call = |tool: &str, given| json!({"name": tool, "arguments": given});
        let answer = ask(server, "tools/call", call("edit", json!({"file": file})));
        std::fs::remove_file(&file).unwrap();
        let content = &answer["result"]["content"];
        assert_eq!(answer["result"]["isError"], false);
        let facts: Value = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(
            (&facts["width"], &facts["shown_at"]),
            (&json!(3136), &json!(0.5))
        );
        // How every JPEG begins.
        assert!(content[1]["data"].as_str().unwrap().starts_with("/9j/"));

        let gone = ask(server, "tools/call", call("edit", json!({"file": file})));
        assert_eq!(gone["result"]["isError"], true);
        let none = ask(server, "tools/call", call("stop_recording", json!({})));
        assert_eq!(none["result"]["isError"], true);
        let unknown = ask(server, "tools/call", call("fly", json!({})));
        assert_eq!(unknown["error"]["code"], -32602);
    }

    #[test]
    fn strange_messages_do_no_harm() {
        let server = &mut server();
        assert_eq!(server.handle(None).unwrap()["error"]["code"], -32700);
        for strange in [json!([]), json!(5), json!({"id": 1})] {
            assert_eq!(
                server.handle(Some(strange)).unwrap()["error"]["code"],
                -32600
            );
        }
        assert_eq!(ask(server, "what", Value::Null)["error"]["code"], -32601);
        assert_eq!(server.handle(Some(json!({"id": 1, "result": {}}))), None);
    }

    #[test]
    fn nobody_answers_what_was_cancelled() {
        let mut server = server();
        let note = json!({"method": "notifications/cancelled", "params": {"requestId": 3}});
        server.shared.cancel(cancelled(&note).unwrap());
        let late = json!({"jsonrpc": "2.0", "id": 3, "method": "ping"});
        assert_eq!(server.handle(Some(late)), None);
        let stop = server.shared.begin(&json!(4)).unwrap();
        server.shared.cancel(json!(4));
        assert!(stop.asked() && !server.shared.end(&json!(4)));
        server.shared.close();
        assert!(server.shared.begin(&json!(5)).is_none());
    }

    #[test]
    fn base64_follows_the_standard() {
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(plain.as_bytes()), coded);
        }
    }
}
