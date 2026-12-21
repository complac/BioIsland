# BioIsland

A Dynamic Island for Windows.

A tiny native app that puts an iOS-style island at the top center of your main screen.

- **Resting:** a black pill. When something is playing it shows the album art, the song title and moving sound bars.
- **Hover:** it springs open into the panel. Move the cursor away and it springs back.
- **Song colors:** while music plays, the accent (buttons, sound bars, highlights) takes the main color of the album cover, brightened so it stays readable. Gray covers keep your own accent, and it goes back to your color when nothing plays. Turn it off with "Match the accent to the song's cover" in the right-click menu.
- **Now Playing:** anything that shows up in Windows' media controls (Spotify, Brave/Chrome/Edge/Firefox, YouTube, Media Player, VLC...). Previous, play/pause and next work.
- **Calendar:** click the date tile to open the month view. Use the arrows or the mouse wheel to move between months, click the month name to see the whole year, and use "Today" to jump back.
- **Clipboard:** keeps the last 25 text items you copy. Click the tile to see them all, and click an item to copy it again.
- **CPU and RAM:** live rings plus a CPU history line. Click the tile to open Task Manager.
- **Accent color:** the color dot button opens presets and a hex box. Type a code like `4F7FD9` and press Enter (Ctrl+V pastes one). Your color is saved in `%APPDATA%\BioIsland\settings.ini`.
- **To-do:** the checklist button opens your to-do list. Click the box to type an objective and press Enter. Click an item to check it off, hover it and click × to delete it, and use "Clear done" to remove the finished ones. The list is saved in `%APPDATA%\BioIsland\todos.txt`.
- **Screenshot:** the camera button (or **Ctrl+PrtScn** from anywhere) freezes the screen. Drag over an area or click a window. "Full screen" takes every monitor. Each screenshot is copied to your clipboard right away and saved in your Windows Screenshots folder (Pictures\Screenshots, or wherever OneDrive keeps it), then opens in the editor.
- **Picture editor:** paint brush, highlighter, arrows, lines, boxes, circles, text, numbered steps, **blur** and **pixelate** (to hide passwords or names) and crop, with 7 colors and 3 sizes. Every change is copied to the clipboard again by itself, so Ctrl+V anywhere pastes the latest version, and screenshots are re-saved too. It can also pin the picture on top of everything (drag to move, scroll to resize, double-click to close), copy the text in the picture (Windows' built-in text recognition), open any other picture with "Edit a picture", and "Save a copy as". Ctrl+Z undoes, Ctrl+C copies, Ctrl+S saves a copy, Esc closes.
- **Move it:** hold an empty spot of the open island and drag it anywhere, even onto another monitor. It stays there after a restart, the open panel always stays on screen, and F9, hide mode and the rest still work. Drop it near the top center and it snaps back, or use "Move back to the top center" in the right-click menu.
- **Rearrange:** hold any of the small buttons on Home, or any tool on the Tools page, and drag it to a new spot. The order is remembered, and tools added in later versions show up at the end.
- **Other buttons:** calculator, File Explorer, Task Manager, Settings and Lock.
- **Tray icon:** BioIsland sits in the system tray (click the ^ arrow by the clock if it's tucked away). Left-click it to hide or show the island, and right-click it for the menu.
- **Two pages:** scroll down or click the dots in the bottom-right corner to switch from Home to **Tools**.
- **Quote:** a quote from [greatquotes.org](https://greatquotes.org). BioIsland reads the list from the site's `script.js` at startup (with a built-in copy for when you're offline). Each time the island opens you get a new one, and clicking the card shows another.
- **Markets:** gold (price per gram of 21k gold, in US dollars), NVIDIA, Apple and Google, each with its percent change since the previous close. Prices come from Yahoo Finance (stocks are delayed about 15 minutes) and are only fetched while the island is open, at most every 5 minutes. Click the card to refresh.
- **Weather:** search any city and it shows the temperature, how it feels, humidity, wind and the next 6 days, in °C or °F. BioIsland never looks up where you are: nothing shows until you search, and only the city you picked is remembered. Weather data by [Open-Meteo.com](https://open-meteo.com) (place names from GeoNames).
- **Notes:** like a real notes app. "New note" starts one, the list on the left shows every note with its first line and date, the trash button moves a note to the Recycle Bin, and everything saves by itself. Each note is a text file in `%APPDATA%\BioIsland\notes`, and "Open in Notepad" opens the one you're on. (If you used the old single notepad, it became your first note.)
- **Devices:** battery levels for wireless devices that report one to Windows (most Bluetooth mice, keyboards, headphones and controllers). The card only appears when at least one device reports a battery. Devices on their own USB receiver usually don't share their battery with Windows.
- **Tools:**
  - **MP4 to MP3:** pick a video or audio file and get a 256 kbps MP3 next to it.
  - **Shrink image:** pick a picture and get a smaller JPEG next to it (max 1920 px on the long side).
  - **Make a GIF:** pick a video (10 fps, 480 px wide, first 15 seconds) or a picture.
  - **Color picker:** click "Pick from screen", then click anywhere. The preview follows your mouse at 120 fps, and the hex code is copied for you.
  - **Timer:** presets from 1 to 60 minutes. While it runs, the countdown shows in the resting island, and it pulses when time is up.
  - **QR code:** paste a link and save the code as a picture in your Pictures folder.
  - **Wallets:** paste a public Bitcoin, Ethereum, Solana or Tron address to see what it holds in coins and US dollars, plus its USDT on Ethereum, Solana and Tron. For Bitcoin it also shows the total received, total sent and number of transactions. Free public data doesn't give total sent and received for Ethereum, Solana or Tron, so the app says so instead of guessing. Data from mempool.space, Blockscout, the Solana public RPC and TronGrid, with prices from CoinGecko. It only ever needs the public address: never type a recovery phrase or private key into anything.
  - **Currency:** convert between about 160 currencies (Jordanian dinar included). Star the ones you use and they show up as favorites with the converted amount. Rates By [Exchange Rate API](https://www.exchangerate-api.com), updated daily and cached so the app asks at most twice a day.
- **Right-click the island** to turn "Start with Windows", "Hide until pulled down from the top", "Hide from screen shares and recordings" or "Match the accent to the song's cover" on or off, take a screenshot, edit a picture, or quit.
- **Hide from screen shares and recordings:** you still see the island, but OBS, Discord, Teams, Zoom, Meet and other screen sharing or recording apps don't (the picture editor and pinned pictures are hidden too). It uses Windows' own capture protection, so it needs Windows 10 version 2004 or newer. A phone camera pointed at your screen or a capture card can of course still see it. This is different from hide mode below, which hides the island from you too.
- **Hide mode:** the island stays out of sight. Hold the left mouse button at the very top-center edge of the screen and drag down to drop it in. It hides again when you move away. In hide mode, right-click that same top-center edge to open the menu.
- **F9** swipes the island up out of sight, and F9 again swipes it back down. There is a tip about this at the bottom of the open panel and in the right-click menu.
- It hides itself while a fullscreen app (a game, a fullscreen video) is in front.

## Why it uses so little RAM

It's one native window drawn with Direct2D's software renderer and DirectWrite. That means no browser engine (Electron), no .NET runtime and no GPU driver loaded into the process. Album art is shrunk to 96×96 as soon as it arrives, clipboard history is capped, and the app hands its idle memory back to Windows after it collapses. The screenshot editor, weather and wallet lookup only load when you open them. The .exe is about 1 MB.

## Run it

Double-click `BioIsland.exe`. Windows SmartScreen may warn you because the file isn't code-signed. Click "More info" and then "Run anyway".

## Build it yourself

1. Install Rust from https://rustup.rs.
2. Run `cargo build --release` in this folder.
3. The app is at `target\release\BioIsland.exe`.

(Cross-compiling from Linux also works: `rustup target add x86_64-pc-windows-gnu`, install `mingw-w64`, then run `cargo build --release --target x86_64-pc-windows-gnu`.)

Requires Windows 10 1809 or later. It looks best on Windows 11, which has the Segoe Fluent Icons font.

The app icon lives in `assets/BioIsland.ico` (and the original `assets/BioIsland.png`).
