# Awesome Capture: user manual

[ภาษาไทย](manual.th.md)

1. [Start](#start)
2. [Take a picture](#take-a-picture)
3. [Capture a long or wide page](#capture-a-long-or-wide-page)
4. [Record the screen](#record-the-screen)
5. [Draw on the screen](#draw-on-the-screen)
6. [Draw on the picture](#draw-on-the-picture)
7. [Zoom](#zoom)
8. [Add a watermark](#add-a-watermark)
9. [Save, copy and keep files small](#save-copy-and-keep-files-small)
10. [Shortcuts](#shortcuts)
11. [Use it from an AI assistant or a program](#use-it-from-an-ai-assistant-or-a-program)
12. [When something goes wrong](#when-something-goes-wrong)

## Start

Open `awesome-capture`. Everything is on one page:

1. Choose **Capture a picture** or **Record the screen**. To draw first, choose
   [**Draw on the screen**](#draw-on-the-screen).
2. Choose what: **Part of the screen**, **Whole screen** or, for pictures,
   **Long page**. Only the options for that choice are shown.
3. Press **Capture** or **Start recording**.

When it is done, the tools to draw and save appear.

![The menu](images/menu.png)

**Open a picture or video…** opens a file you already have: a PNG or JPEG
picture, or a [video](#open-a-video).

Only one window opens at a time. If you start the app again, the window you
already have comes to the front.

### On Windows

1. Download the file for Windows from the
   [newest release](https://github.com/natepboat/awesome-capture/releases/latest).
2. Right-click it, choose **Extract All…**, and keep the folder where you like.
3. Open `awesome-capture.exe`. If Windows shows a warning the first time, press
   **More info**, then **Run anyway**.

### On a Mac

1. Open `Awesome Capture.dmg` and drag **Awesome Capture** to **Applications**.
2. Open it from Applications. The first time, macOS says that it cannot check the
   app. Press **Done**, go to System Settings > Privacy & Security, scroll down and
   press **Open Anyway**.
3. Start a capture. macOS asks for **Screen Recording**, which the app needs to
   capture or record anything. Switch **Awesome Capture** on in System Settings,
   then quit the app and open it again.

For a long page, macOS also asks for **Accessibility**, so that the app can scroll
for you. If you choose **I scroll**, it is not needed.

The menu stays on top and shows on all your desktops, also above apps in full screen.
So do the buttons during a capture or recording, and the toolbar while you draw. If the
menu is in the way, move it or press the yellow button. It then waits at the right end
of the Dock.

The editor, which opens after a capture, is an ordinary window.

After you install a newer version, macOS may ask again. If Awesome Capture is already
switched on in the list but captures nothing, select it, remove it with **−**, and
start a capture again.

### On Linux

Some desktops that use Wayland ask you to share the screen each
time. See [the limits](#linux-with-wayland).

## Take a picture

1. Choose **Capture a picture** and **Part of the screen**.
2. Press **Capture**. The app hides and the screen turns darker.
3. Drag over the part you want. Press Esc to cancel.

**Whole screen** captures everything on the monitor where the mouse is.

To capture an open menu, set **Start** to **After 3 s** or **After 10 s**. A
small window counts down while you open it. Press Esc or **Cancel** to stop the
countdown. The next time you open the app, **Start** is back to **At once**.

When you are done with a picture, press **‹ New capture or recording**.

## Capture a long or wide page

1. Open the page, PDF or document, and scroll to where the capture should start.
2. In the app, choose **Capture a picture** and **Long page**.
3. Choose which way the page goes on:
   - **Down** for long pages
   - **To the right** for wide tables
   - **Both** for a large sheet that is both long and wide
4. Choose who scrolls: **Scroll for me** or **I scroll**.
5. Press **Capture** and drag over **only the part that scrolls**. Leave out
   toolbars and scroll bars.
6. Press Esc as soon as you have enough. You keep everything up to there.

### Scroll for me

Leave the mouse alone while the app scrolls. A small panel shows the progress.

The capture stops by itself at the end of the page. If you do not need all of
it, press Esc or **Done**, or move the mouse.

### I scroll

Use this if an app does not scroll by itself, or if you want only part of a
page. It works for **Down** and **To the right**.

Scroll the page yourself, at your own speed, then press Esc or **Done**. You can pause,
and you can scroll back up. Nothing is captured twice.

If you jump very far at once, the panel may say **Lost the place**. Scroll back
until you see something you already passed, and it goes on from there.

### Good to know

- A page header that stays in place while scrolling appears only once.
- **Both** starts from the current position and takes longer, because the app
  goes through the page row by row.
- Large videos that play on the page can disturb the joining. Leave them out of
  the area if you can.

## Record the screen

1. Choose **Record the screen**.
2. Choose **Part of the screen** or **Whole screen**.
3. Choose the kind of **File**:
   - **Video (MP4)**: smooth and small. Best for most recordings.
   - **Animated GIF**: plays by itself in chats, documents and web pages. Best
     for clips of a few seconds, because longer ones become large.
4. Choose the **Size**. A smaller size makes a smaller file.
5. Press **Start recording**. For a part of the screen, drag over it.
6. To finish, press Esc, or **Done** in the small panel.
7. Press **Play** below the picture to watch it, and **Pause** to stop.
8. Draw on it or add a watermark if you like (see below).
9. Press **Save recording…**.

Recordings have no sound. The mouse pointer is included. While you record, Esc
ends the recording and does not reach other apps.

### Open a video

Press **Open a picture or video…** on the first page and choose an MP4, M4V, MOV
or GIF file. You can then do everything you can do with a recording: play it,
draw on it, add a watermark, and save frames as pictures.

- Your file never changes. Save the result under another name.
- The sound does not play in the app, but it is kept when you save.
- Most MP4 files work. If a video is in another format, such as H.265 (HEVC)
  from some phones, the app tells you.
- A very large video can play slowly here. The saved file has the right speed.

### Draw on a recording

The drawing tools and the watermark work on recordings too:

1. Drag the slider next to **Play** to the moment where the drawing should
   appear.
2. Draw. The drawing shows from that moment, for 2 seconds.
3. To change how long it shows, move **Show for**. To keep it on all the time,
   tick **Show during the whole recording**.

Each drawing has a colored bar below the slider that shows when it is on screen.
Drag the bar to move the drawing to another time. Click it to go there.

- A watermark is always on, during the whole recording.
- **Magnifier** enlarges the moving picture as it plays.
- Saving with drawings takes about as long as the recording itself. Without
  drawings it is immediate.

### Save frames as pictures

Next to **As pictures**:

- **This frame…** saves the moment you are looking at, as PNG, JPEG or PDF.
- **Many frames…** saves a series of PNG pictures. **Between frames** sets the time
  from one to the next: 1 second at first, and anything from 0.5 to 5 seconds.
  Tick **Every single frame** to save them all.

For **Many frames…**, choose where to save. The app makes a new folder there
called `recording-frames`. Each name has the number and the time, such as
`frame-00002-at-1.00s.png`. Press **Cancel** to stop. The pictures saved so far
stay.

Both include the drawings that show at that time, and the watermark.

Every single frame of a long recording takes a lot of space. A full screen can
need more than 10 MB for each second.

## Draw on the screen

Draw over whatever is on your screen, for example to explain something, then
capture or record it.

![Drawing on the screen](images/drawing.png)

1. Choose **Draw on the screen** and press **Start drawing**. A small toolbar opens
   on top of everything. Drag it by an empty spot if it is in the way.
2. Draw. The [tools](#draw-on-the-picture) are the same as for pictures. You can
   hide private details after you capture or record.
3. To click or scroll in your apps, press **Use the mouse** (the first button).
   The drawings stay where they are. Pick a tool to draw again.
4. Press **Capture** for a picture, or **Record** for a recording. Tick **Only a
   part** first to choose an area.

While you record, you can go on drawing and using your apps. A drawing appears
in the recording once you let go of the mouse, and goes away when you remove it.
**Clear** removes all drawings. Press Esc or **Done** to finish.

The toolbar is not in the picture or recording. You can still move, change or
delete each drawing afterwards.

**Close** ends drawing without a capture. So does Esc, when **Select** is chosen and
nothing is selected.

## Draw on the picture

![The editor](images/editor.png)

The tools appear once you have captured, recorded or opened something. They are
small pictures under **Draw**. Rest the mouse on one to see its name and what it
does. Choose one, then drag on the picture.

| Tool | What it does | Hold Shift for |
| --- | --- | --- |
| **Pencil** | Draws by hand | A straight line |
| **Highlighter** | Marks text in a see-through color | A straight line |
| **Rectangle** | Draws a rectangle | A square |
| **Oval** | Draws an oval | A circle |
| **Triangle** | Draws a triangle | Equal sides |
| **Line** | Draws a line | A level, upright or diagonal line |
| **Arrow** | Drag to what it should point at | A level, upright or diagonal arrow |
| **Text** | Click, then type in the box on the left | |
| **Hide** | Drag over [private details](#hide-private-details) to blur or cover them | A square |
| **Magnifier** | Drag over a detail to show it enlarged in the picture | |

Set **Color** and **Thickness**. **Filled** fills a shape. The highlighter keeps a
color and thickness of its own.

For text, you can also set:

- **Font**: any font on your computer. **Standard** is a good choice for most uses.
  If a font lacks some letters, such as Thai ones, those come from another font.
- **B** (bold) and **I** (italic)
- **Text size**

To change something later, choose **Select** and click it. You can then drag it,
pull its corners, change its color, or press **Delete** (the bin). **Undo** and
**Redo** (the curved arrows) go back and forward.

### Hide private details

Choose **Hide** (the crossed-out eye) and drag over a name, an address or a face.
Then choose how to hide it:

- **Blur** leaves only soft colors. It looks best, and suits names and faces.
- **Solid color** covers it with a box, and nothing is left below.

For passwords, card numbers and the like, always use **Solid color**. Blurred letters
can sometimes be guessed.

The saved or copied file does not contain what you hid, and a **Magnifier** does not
show it either. Until you save, you can still move the hidden part or delete it.
Before you share a file, open it and check that everything is covered.

In a recording, a part is hidden from the moment you place it, for as long as **Show
for** says, like any other drawing. Before and after that, the details can be seen. To
hide them from start to end, tick **Show during the whole recording**. The hidden part
does not follow things that move, so make it large enough.

## Zoom

There are two kinds:

- **To look closer while you work**: choose **Zoom to area** and drag over a
  part. The **−**, **+**, **Fit** and **100%** buttons are below the picture.
  You can also hold Ctrl (Cmd on a Mac) and turn the mouse wheel. This does not
  change the saved picture.
- **To show others a detail**: use **Magnifier**. The enlarged part stays in the
  saved picture. Choose **Select** to move or resize it.

## Add a watermark

1. Tick **Watermark**.
2. Choose **Text** and type it, or choose **Logo** and press **Choose logo…**
   (PNG or JPEG; a PNG with a transparent background looks best).
3. Set **Size** and **Strength**. A lower strength is more transparent.
4. Choose one of the nine places under **Position**, or tick **Repeat over the
   whole picture**.

The app remembers your watermark for the next capture.

## Save, copy and keep files small

Press **Save as…** and choose the file type, or press **Copy** to paste the
picture into another app.

| Type | Best for |
| --- | --- |
| **PNG** | Text and web pages. Always sharp |
| **JPEG** | Photos. Often smaller |
| **PDF** | Printing and long documents |

To make the file smaller, open **Smaller file, PDF pages**:

- Choose a **Size** below 100%. This has the biggest effect.
- For JPEG, lower the **JPEG quality**. 85 is a good start.

**Split PDF into A4 pages** matters only for PDF. It cuts a long capture into
ordinary A4 pages for printing, between lines of text where it can. Without it,
the PDF has one very long page.

After saving, the bottom line shows where the file is and how large it is.

## Shortcuts

| Keys | What they do |
| --- | --- |
| Ctrl + Alt + S (Ctrl + Option + S on a Mac) | Choose an area to capture, from any app. During a scrolling capture or a recording: finish |
| Ctrl + Z | Undo |
| Ctrl + Y, or Ctrl + Shift + Z | Redo |
| Delete | Remove the selected mark |
| Esc | Finish a scrolling capture or a recording. Cancel the countdown or choosing an area. Unselect a mark |
| Ctrl + mouse wheel | Zoom |

On a Mac, use Cmd in place of Ctrl for everything except the first one.

The first shortcut works only while the app is open. The app shows it at the
bottom of the menu if it is available.

## Use it from an AI assistant or a program

A second program, `awesome-capture-cli`, does the same work without a window. It
is in the same folder as the app. On a Mac it is inside the app:
`/Applications/Awesome Capture.app/Contents/MacOS/awesome-capture-cli`. There, macOS
gives the permission to capture to the program that starts it, such as Terminal.

### AI assistants

Assistants that support MCP (Model Context Protocol) can capture, record, draw
and save frames for you. You only have to tell the assistant where the program is.

For Claude Code, run this once, with the path on your computer:

```
claude mcp add awesome-capture -- "C:\Tools\awesome-capture-cli.exe" mcp
```

For most other assistants, add this to their MCP settings:

```json
{
  "mcpServers": {
    "awesome-capture": {
      "command": "C:\\Tools\\awesome-capture-cli.exe",
      "args": ["mcp"]
    }
  }
}
```

Then ask, for example: "Capture the left half of my screen and circle the error",
or "Record my screen while you run the test".

**The assistant sees what is on your screen.** What it captures is sent to the
company that runs it. Close private things first, and keep your assistant's
question before each use switched on if you want to decide every time.

It never writes over a file unless it asks for that explicitly, and never changes
a picture or video that it opens.

### Programs and scripts

```
awesome-capture-cli capture --out page.png --region 80,105,840,612 --scroll down
awesome-capture-cli record --out clip.mp4 --seconds 10
awesome-capture-cli edit page.png --out marked.png --drawings marks.json --watermark "Draft"
awesome-capture-cli frames clip.mp4 --out pictures --every 0.5
awesome-capture-cli info
```

Each command prints one line of JSON, such as
`{"bytes":48213,"file":"C:\\page.png","height":4310,"ok":true,"width":840}`. If it fails,
`ok` is `false` and `error` says why.

Add `--help` after a command to see all its options. `marks.json` is a list of
drawings, with positions in pixels:

```json
[
  {"shape": "rectangle", "from": [20, 190], "to": [430, 240], "color": "#e22323"},
  {"shape": "text", "from": [460, 195], "text": "Look here", "size": 36, "bold": true},
  {"shape": "highlighter", "from": [30, 380], "to": [300, 380]}
]
```

The shapes are `rectangle`, `oval`, `triangle`, `line`, `arrow`, `pencil`,
`highlighter`, `text`, `magnifier`, `blur` and `cover`. An arrow points at `to`. Use
`cover`, a solid box, for passwords and numbers. In a video, `start` and `end` set the seconds during which a
drawing shows.

## When something goes wrong

**The capture stops too early, or the same part repeats.**
Choose the area again without toolbars, scroll bars and moving parts. If that
does not help, choose **I scroll**.

**"The picture changed too much to follow".**
Something on the page moved or loaded while the app was scrolling. Scroll
through the page once so that everything loads, then try again.

**A web page has gaps or grey boxes.**
Its pictures load only when you reach them. Scroll to the end once, go back to
the top, then capture.

**Nothing scrolls.**
Click once inside the document and try again. If it still does not scroll, choose
**I scroll**.

**On a Mac, the picture shows only the desktop background.**
Allow Screen Recording as described under [On a Mac](#on-a-mac), then quit the app and
open it again.

**The recording is not smooth.**
Record a smaller area, or choose a smaller **Size**.

### Linux with Wayland

Wayland limits what apps may do. Depending on your desktop:

- The system may ask you to share the screen, sometimes for every capture.
- The app may not be able to scroll for you. Choose **I scroll**.
- Ctrl + Alt + S and Esc may not work while another app is in front. Use the buttons.
- The small panel may appear in the capture if it covers the area.
- The toolbar for drawing on the screen appears in recordings. You cannot use
  your apps while it is open.
- The mouse pointer may be missing from recordings.

If your login screen offers an X11 (Xorg) session, these limits do not apply there,
except that the small panel and the drawing toolbar can still appear in
recordings.
