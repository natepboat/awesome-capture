# Awesome Capture

A screen capture tool for Windows, macOS and Linux.

- **Scrolling capture**: joins a long web page, PDF or document into one picture,
  down, sideways, or both. The app scrolls, or you do.
- **Recording**: saves part of the screen or all of it as MP4 or GIF, without sound.
- **Markup** on pictures and recordings: pencil, highlighter, rectangle, oval, triangle,
  line, arrow, text in any font, and a magnifier that enlarges a detail. On a recording,
  each shows only at its own time.
- **Privacy**: blurs or covers private details, in pictures and recordings.
- **Drawing on the live screen**, then capturing or recording it with the drawings.
- **Frames**: saves one frame of a recording as a picture, one every 0.5 to 5 seconds,
  or all of them.
- **Your own files**: opens pictures and videos (MP4, MOV, GIF) for markup, and keeps the
  sound of a video.
- **Watermark**: your text or logo, once or repeated over the whole picture.
- **Small files**: compact PNG, adjustable JPEG quality, scaled-down saving, and PDF.
- **For programs and AI assistants**: every feature from the command line with JSON
  results, and as an MCP server.

![The menu](docs/images/menu.png)

![The editor](docs/images/editor.png)

**User manual: [English](docs/manual.en.md) · [ภาษาไทย](docs/manual.th.md)**

## Download

[The newest release](https://github.com/natepboat/awesome-capture/releases/latest) has
the app for Windows, for a Mac with an Apple chip, and for Linux.

## Build

Install [Rust](https://rustup.rs) (1.96 or newer) and a C++ compiler, then:

```
cargo build --release
```

The programs are `target/release/awesome-capture`, the app, and
`target/release/awesome-capture-cli`, for programs and AI assistants (`.exe` on Windows).

On a Mac, `bash packaging/macos/package.sh` then makes `Awesome Capture.app` and a
disk image with it in `target/macos`.

Install [NASM](https://www.nasm.us) as well if you can. It is optional, but
without it MP4 recording of very large screens is less smooth.

On Linux, first install the libraries listed in
[build.yml](.github/workflows/build.yml).

## Command line

```
awesome-capture                      open the app
awesome-capture picture.png          open a picture or video in the editor

awesome-capture-cli capture --out page.png --region 80,105,840,612 --scroll down
awesome-capture-cli record --out clip.mp4 --seconds 10
awesome-capture-cli edit page.png --out marked.png --drawings marks.json
awesome-capture-cli frames clip.mp4 --out pictures --every 0.5
awesome-capture-cli info             list the screens, or describe a file
awesome-capture-cli mcp              serve an AI assistant over standard input and output
```

Each command prints one line of JSON and ends with code 0, 1 if it failed, or 2 if
the options were wrong. `awesome-capture-cli COMMAND --help` lists the options.
Without `--seconds`, `record` goes on until it reads a line from standard input.

The [manual](docs/manual.en.md#use-it-from-an-ai-assistant-or-a-program) shows how to
describe drawings and how to connect an AI assistant.

## State of testing

| System | State |
| --- | --- |
| Windows 10 | Tried by hand with Edge (web pages, tables, PDF), Notepad and WordPad |
| macOS | Tried by hand on a Mac with an Apple chip, also above Chrome in full screen |
| Linux | Not tried yet |

`cargo test` checks the joining of pictures, markup, saving and recording
without needing a screen.
