<p align="center">
  <img src="assets/playport-logo.png" alt="PlayPort" width="96">
</p>
<h1 align="center">PlayPort</h1>
<p align="center"><b>Play your consoles through a capture card, on Windows and macOS</b></p>

<p align="center">
  <a href="#-features"><b>Features</b></a> •
  <a href="#-installation"><b>Installation</b></a> •
  <a href="docs/USAGE.md"><b>Usage</b></a> •
  <a href="docs/DEVELOPMENT.md"><b>Development</b></a> •
  <a href="https://github.com/coelhomarcus/playport/issues"><b>Issues</b></a>
</p>

PlayPort is an open-source player for capture cards. It shows a console, or any other source connected through a capture card, in a window or fullscreen with its sound, and aims for the lowest latency it can measure. Pick the device once and PlayPort reopens it on the next launch. The interface is in English and Brazilian Portuguese.

## 🌟 Features

- **Preview:** the picture fills the window or the screen with **Fit**, **Stretch**, **1:1 pixels** or **Integer scale**, and reconnects on its own when the input drops.
- **Picture:** forced aspect ratios such as 4:3 and 8:7, overscan crop, deinterlacing for 480i games, and brightness, contrast, saturation and gamma.
- **Filters:** a CRT simulation with arcade, tube TV and studio monitor looks, composite and S-Video signals and a rolling scan, and **Sharpen** for HD consoles.
- **Audio:** monitoring through any output, with volume, mute and a delay to line the sound up with the picture.
- **Pause menu:** press **Esc** for tool windows you can drag, resize and pin over the game, screenshots with **F12**, and a frame time graph.
- **Diagnostics:** reports with frame timing, capture latency, lost frames, signal state and audio clocks, and synthetic test patterns, HDR included.

## ⚡ Installation

1. Download the disk image for macOS or the portable executable for Windows from [Releases](https://github.com/coelhomarcus/playport/releases).
2. On macOS, open `playport-v<version>-macos-universal.dmg` and drag `PlayPort.app` to Applications. On Windows, run `playport-v<version>-windows-x64.exe` directly.
3. Connect the capture card, choose the device and its mode on the home screen, and click **Open preview**.

The macOS app runs on Apple Silicon and Intel and asks for camera and microphone permission when it opens an input. Its ad hoc signature is not yet notarized. The Windows executable targets Windows 11 x64, is unsigned, and needs the [Visual C++ Redistributable](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist) if the MSVC runtime is missing.

## 🎮 Usage

| Key | Action |
| --- | --- |
| **Esc** or right click | Open or close the pause menu |
| Double click | Toggle fullscreen |
| **F12** | Save a screenshot to `Pictures/PlayPort` |
| **M** | Mute or unmute the monitored audio |

The [usage guide](docs/USAGE.md) covers the home screen, profiles, every window of the pause menu and the filters.

## 🧰 Development

Install Rust through `rustup`. The repository pins the toolchain. The [development guide](docs/DEVELOPMENT.md) covers the platform SDKs, the diagnostics commands, packaging and releases.

```bash
cargo run --release --locked                  # open the app
cargo test --locked                           # run the tests
cargo run --release --locked -- --list        # list capture devices and modes
cargo run --release --locked -- --synthetic nv12 --seconds 20 --report synthetic.txt
```

**Built with:** Rust, wgpu, egui, winit and cpal, on AVFoundation and Metal on macOS and Media Foundation and Direct3D 12 on Windows.

## 🤝 Contributing and credits

Found a bug or have an idea? [Open an issue](https://github.com/coelhomarcus/playport/issues). Commits follow Conventional Commits in English.

The interface uses the [Inter](https://rsms.me/inter/) font under the [SIL Open Font License](assets/fonts/Inter-OFL.txt). The CRT filter is written from the ideas in Timothy Lottes' public domain CRT shader, and its rolling scan follows the Blur Busters CRT Beam Simulator by Mark Rejhon and Timothy Lottes.
