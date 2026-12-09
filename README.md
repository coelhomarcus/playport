<p align="center">
  <img src="assets/playport-logo.png" alt="PlayPort" width="128">
</p>
<h1 align="center">PlayPort</h1>
<p align="center"><b>Play your consoles through a capture card, on Windows</b></p>

<p align="center">
  <a href="#-features"><b>Features</b></a> •
  <a href="#-installation"><b>Installation</b></a> •
  <a href="docs/USAGE.md"><b>Usage</b></a> •
  <a href="docs/DEVELOPMENT.md"><b>Development</b></a> •
  <a href="https://github.com/coelhomarcus/playport/issues"><b>Issues</b></a>
</p>

PlayPort is an open-source player for capture cards. It shows a console, or any other source connected through a capture card, in a window or fullscreen with its sound, and aims for the lowest latency it can measure. Keep a profile for each console and PlayPort reopens the last one on the next launch. The interface is in English and Brazilian Portuguese.

## 🌟 Features

- **Profiles:** one per console, each with its name and icon, capture device and mode, audio output, picture, filters, fullscreen and preferred monitor. Start one from a template for HD, 480i or 16-bit consoles, then duplicate, favorite, import and export them as JSON files. A profile can open by itself when its capture device connects.
- **Preview:** the picture fills the window or the screen with **Fit**, **Stretch**, **1:1 pixels** or **Integer scale**, resampled with sharp nearest-neighbor pixels by default or with bilinear, bicubic, Lanczos, xBRZ, ScaleFX or AMD FSR 1, with optional FXAA anti-aliasing before any of them and supersampling when the window is smaller than the picture, and reconnects on its own when the input drops.
- **Picture:** forced aspect ratios such as 4:3 and 8:7, overscan crop, deinterlacing for 480i games, brightness, contrast, saturation and gamma, HDR inputs tone mapped for an SDR screen, bars filled with a blurred copy of the picture, and frames shown as they arrive on VRR displays.
- **Filters:** a CRT simulation with arcade, tube TV and studio monitor looks, composite and S-Video signals and a rolling scan; LCD and handheld looks for the Game Boy, Game Boy Pocket, Game Boy Color, Game Boy Advance and a generic retro LCD, with a pixel grid and optional ghosting; color LUTs from `.cube` files or warm, cool, cinema, neon, black and white and retro handheld presets, with a strength control, that combine with any other filter and resampling method and grade before or after a screen filter; an optional artistic pack with cartoon, posterize, limited palette, retro dithering and monochrome styles; and **Sharpen** for HD consoles, with contrast-adaptive sharpening after AMD CAS.
- **Audio:** monitoring through any output, with volume, mute, a delay to line the sound up with the picture, a level meter, a three-band equalizer and a night mode for playing quietly.
- **Pause menu:** press **Esc** for tool windows you can drag, resize and pin over the game, screenshots with **F12**, a frame time graph with the cadence of the source on the display, and a mini player that stays above other windows.
- **Instant replay and recording:** press **F9** to save the last 30 seconds to 20 minutes of the game, or **F8** to start and stop a recording. **Shift+F9** saves only the last seconds. Both are MP4 files (H.264 or HEVC on the graphics card's encoder, AAC sound) with the game audio and an optional microphone, each at its own volume, encoded off the preview's path so the picture keeps its latency, and still playable if PlayPort stops before a recording ends. They can hold the picture as captured or as shown, with its filters, and the shortcuts can work while another app has the focus.
- **Gallery:** the screenshots, recordings and replays in a grid, newest first, filtered by kind, with a viewer for pictures, a player with a seek bar, volume and fullscreen for videos, cutting a clip out of a video without encoding it again, copying a screenshot to the clipboard, and buttons to show a file in File Explorer, open it in its app or move it to the Recycle Bin, on the home screen or as a window of the pause menu.
- **Themes:** **Vice**, a sunset of blue, magenta and orange, is the default, and **Classic** keeps PlayPort's original green look. Each theme brings its own logo and window icon.
- **Diagnostics:** reports with frame timing, capture latency, lost frames, signal state and audio clocks, and synthetic test patterns, HDR included.

## ⚡ Installation

1. Download `PlayPort.App-win-Setup.exe` from the [latest release](https://github.com/coelhomarcus/playport/releases/latest) and run it. It installs for your user only, without administrator rights, and opens PlayPort.
2. Connect the capture card, choose the device and its mode on the home screen, and click **Open preview**. Add a profile for each console on the **Profiles** page.

PlayPort updates itself: it downloads a new version in the background and installs it when you close the app. Turn this off on the **Settings** page. Prefer no installer? `PlayPort.App-win-Portable.zip` runs from any folder and updates itself too.

PlayPort targets Windows 11 x64 and is not code-signed, so on the first download Windows SmartScreen may say it protected your PC: choose **More info**, then **Run anyway**. Updates install without that warning. Profiles and settings stay in `%LOCALAPPDATA%\PlayPort`, through updates and uninstalls.

## 🎮 Usage

| Key | Action |
| --- | --- |
| **Esc** or right click | Open or close the pause menu |
| Double click | Toggle fullscreen |
| **F12** | Save a screenshot, by default to `PlayPort` in your Pictures folder |
| **F9** | Save the replay, the last 30 seconds by default, by default to `PlayPort` in your Videos folder |
| **F8** | Start or stop a recording |
| **M** | Mute or unmute the monitored audio |
| Hold **C** | See the original picture, without filters, the LUT, the picture adjustments, deinterlacing, FXAA and the resampling method (FSR 1, xBRZ…) |

These are the defaults: on the **Shortcuts** page of the home screen or the pause menu, click a key and press another, a side or middle mouse button, or Ctrl, Shift or Alt alone, with Ctrl, Shift or Alt as modifiers if you like. **Esc**, right click and double click stay fixed.

The [usage guide](docs/USAGE.md) covers the home screen, the profile manager, every window of the pause menu and the filters.

## 🧰 Development

Install Rust through `rustup`. The repository pins the toolchain. The [development guide](docs/DEVELOPMENT.md) covers the Windows SDK, the diagnostics commands, packaging and releases.

```powershell
cargo run --release --locked                  # open the app
cargo test --locked                           # run the tests
cargo run --release --locked -- --list        # list capture devices and modes
cargo run --release --locked -- --synthetic nv12 --seconds 20 --report synthetic.txt
```

**Built with:** Rust, wgpu, egui, winit and cpal, on Media Foundation and Direct3D 12.

## 🤝 Contributing and credits

Found a bug or have an idea? [Open an issue](https://github.com/coelhomarcus/playport/issues). Commits follow Conventional Commits in English.

The interface uses the [Inter](https://rsms.me/inter/) font under the [SIL Open Font License](assets/fonts/Inter-OFL.txt). The CRT filter is written from the ideas in Timothy Lottes' public domain CRT shader, and its rolling scan follows the Blur Busters CRT Beam Simulator by Mark Rejhon and Timothy Lottes. xBRZ is written from Zenju's published algorithm. ScaleFX is ported from the shaders by Sp00kyFox and FSR 1 from AMD FidelityFX Super Resolution 1.0, both under the MIT license.
