# BioIsland

A Dynamic Island for Windows.

A tiny native app that puts an iOS-style island at the top center of your main screen.

- **Resting:** a black pill. When something is playing it shows the album art, the song title and moving sound bars.
- **Hover:** it springs open into the panel. Move the cursor away and it springs back.
- **Now Playing:** anything that shows up in Windows' media controls (Spotify, Brave/Chrome/Edge/Firefox, YouTube, Media Player, VLC...). Previous, play/pause and next work.
- **Calendar:** click the date tile to open the month view. Use the arrows or the mouse wheel to move between months, click the month name to see the whole year, and use "Today" to jump back.
- **Clipboard:** keeps the last 25 text items you copy. Click the tile to see them all, and click an item to copy it again.
- **CPU and RAM:** live rings plus a CPU history line. Click the tile to open Task Manager.
- **Accent color:** the color dot button opens presets and a hex box. Type a code like `4F7FD9` and press Enter (Ctrl+V pastes one). Your color is saved in `%APPDATA%\BioIsland\settings.ini`.
- **To-do:** the checklist button opens your to-do list. Click the box to type an objective and press Enter. Click an item to check it off, hover it and click × to delete it, and use "Clear done" to remove the finished ones. The list is saved in `%APPDATA%\BioIsland\todos.txt`.
- **Other buttons:** screen snip, calculator, File Explorer, Task Manager, Settings and Lock.
- **Tray icon:** BioIsland sits in the system tray (click the ^ arrow by the clock if it's tucked away). Left-click it to hide or show the island, and right-click it for the menu.
- **Two pages:** scroll down or click the dots in the bottom-right corner to switch from Home to **Tools**.
- **Quote:** a quote from [greatquotes.org](https://greatquotes.org). BioIsland reads the list from the site's `script.js` at startup (with a built-in copy for when you're offline). Each time the island opens you get a new one, and clicking the card shows another.
- **Markets:** gold (price per gram of 21k gold, in US dollars), NVIDIA, Apple and Google, each with its percent change since the previous close. Prices come from Yahoo Finance (stocks are delayed about 15 minutes) and are only fetched while the island is open, at most every 5 minutes. Click the card to refresh.
- **Notes:** a notepad that saves itself to `%APPDATA%\BioIsland\notes.txt`. "Open in Notepad" opens the same file.
- **Devices:** battery levels for wireless devices that report one to Windows (most Bluetooth mice, keyboards, headphones and controllers). The card only appears when at least one device reports a battery. Devices on their own USB receiver usually don't share their battery with Windows.
- **Tools:**
  - **MP4 to MP3:** pick a video or audio file and get a 256 kbps MP3 next to it.
  - **Shrink image:** pick a picture and get a smaller JPEG next to it (max 1920 px on the long side).
  - **Make a GIF:** pick a video (10 fps, 480 px wide, first 15 seconds) or a picture.
  - **Color picker:** click "Pick from screen", then click anywhere. The preview follows your mouse at 120 fps, and the hex code is copied for you.
  - **Timer:** presets from 1 to 60 minutes. While it runs, the countdown shows in the resting island, and it pulses when time is up.
  - **QR code:** paste a link and save the code as a picture in your Pictures folder.
  - **Currency:** convert between about 160 currencies (Jordanian dinar included). Star the ones you use and they show up as favorites with the converted amount. Rates By [Exchange Rate API](https://www.exchangerate-api.com), updated daily and cached so the app asks at most twice a day.
- **Right-click the island** to turn "Start with Windows" or "Hide until pulled down from the top" on or off, or to quit.
- **Hide mode:** the island stays out of sight. Hold the left mouse button at the very top-center edge of the screen and drag down to drop it in. It hides again when you move away. In hide mode, right-click that same top-center edge to open the menu.
- **F9** swipes the island up out of sight, and F9 again swipes it back down. There is a tip about this at the bottom of the open panel and in the right-click menu.
- It hides itself while a fullscreen app (a game, a fullscreen video) is in front.

## Why it uses so little RAM

It's one native window drawn with Direct2D's software renderer and DirectWrite. That means no browser engine (Electron), no .NET runtime and no GPU driver loaded into the process. Album art is shrunk to 96×96 as soon as it arrives, clipboard history is capped, and the app hands its idle memory back to Windows after it collapses. The .exe is about 600 KB (most of that is the icon).

## Run it

Double-click `BioIsland.exe`. Windows SmartScreen may warn you because the file isn't code-signed. Click "More info" and then "Run anyway".

## Build it yourself

1. Install Rust from https://rustup.rs.
2. Run `cargo build --release` in this folder.
3. The app is at `target\release\BioIsland.exe`.

(Cross-compiling from Linux also works: `rustup target add x86_64-pc-windows-gnu`, install `mingw-w64`, then run `cargo build --release --target x86_64-pc-windows-gnu`.)

Requires Windows 10 1809 or later. It looks best on Windows 11, which has the Segoe Fluent Icons font.

The app icon lives in `assets/BioIsland.ico` (and the original `assets/BioIsland.png`).
