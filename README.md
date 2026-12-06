# PlayPort

<img src="assets/playport-logo.png" alt="PlayPort phosphor-green P with a play symbol" width="144">

PlayPort is a capture-card preview and diagnostics app for Windows and macOS. The [original technical plan](docs/plans/playport-original-technical-plan.md) defines the project phases. The [validation log](docs/validation.md) records the tested configurations and results.

## Build and run

Install Rust through `rustup`. The repository pins the toolchain and includes `Cargo.lock`. On macOS, install the SDK through Xcode or the Command Line Tools. On Windows x64, use Rust MSVC with the Windows SDK and the C++ build tools.

```sh
cargo run --release --locked
```

The home screen is laid out like the pause menu. The header shows the chosen input with its mode, audio and whether it is ready, the current page opens as a tool window in the middle, and the bar at the bottom holds the **Video**, **Audio**, **Startup** and **Shortcuts** pages, **Refresh devices** and **Open preview**. The interface uses the embedded Inter font. Use Tab and Enter or the mouse. On **Video**, choose the capture device, resolution and frame rate. **Advanced format** lists the pixel formats and color variants available for that combination. Longer option lists include a filter. Use **Audio** to enable monitoring and select an input and output. **Open preview** saves the profile after the app submits its first frame. On **Startup**, enable **Reopen this preview at startup** to restore the profile on the next launch. If the saved mode is unavailable, the app returns to device selection.

Use the **PT**/**EN** switch at the top left to switch between Brazilian Portuguese and English. PlayPort remembers the language across launches.

Use `--setup` to open device selection even when a profile is set to reopen automatically. To keep different profiles, configure with `--setup --profile profile.json` and launch with `--profile profile.json`. The default profile is `~/Library/Application Support/PlayPort/profile.json` on macOS and `%LOCALAPPDATA%\PlayPort\profile.json` on Windows. The diagnostics commands also accept device and mode indices.

In a profile preview, press **Esc** and choose **Home screen** to change the selection in the same window. PlayPort checks for connected inputs again when the home screen opens, and **Refresh devices** lists an input connected while it is open. **Back to preview** discards the edits. **Apply changes** reopens each stream whose route changed.

If the video input disconnects, the preview goes black and PlayPort tries to reopen the same device and mode every second. Audio keeps its current session. Open the menu and choose **Home screen** to pick a different input while waiting. If the device returns without the saved mode, PlayPort opens device selection and displays the error.

```sh
cargo build --release --locked
cargo run --release --locked -- --list
cargo run --release --locked -- --synthetic nv12 --seconds 20 --report synthetic.txt
cargo run --release --locked -- --synthetic reconnect --seconds 9 --report reconnect.txt
```

To open a physical source, use the device and mode indices from `--list`. Entries marked unavailable are outside the current capture support.

```sh
cargo run --release --locked -- --capture 0 0 --seconds 20 --report capture.txt
```

On macOS, native NV12 capture with IOSurface buffers can also use the experimental Metal import path.

```sh
cargo run --release --locked -- --capture 0 0 --video-path iosurface --seconds 20 --report capture-metal.txt
```

`--video-path upload` selects the default copy-and-upload path. The `iosurface` path requires a native NV12 mode and IOSurface buffers on macOS. Import failures appear in the diagnostics.

macOS may ask for camera permission when opening the input. To check shader output and IOSurface import on a Mac with Metal, run `cargo test --locked -- --include-ignored`. The synthetic mode accepts `nv12`, `yuy2`, `uyvy`, `mjpeg`, and `p010`. Use `--hide-controls` to disable the preview menu during measurements. The window stays open until closed when `--seconds` is omitted.

The preview uses the full window. Press **Esc** or right-click to open or close the pause menu. The menu leaves the video sharp behind it, only slightly darkened, so each change shows as you make it. It shows the time, date and session length, the input with its mode and signal, a **PT**/**EN** language switch, and an icon bar at the bottom. Hover an icon to see its name. The **Display**, **Picture**, **Filters**, **Audio**, **Signal**, **Performance** and **Shortcuts** icons open floating windows, each titled with its icon, that you can drag, resize from any edge or corner up to half again their default width, close, or pin. A dropped window snaps to the edges of the screen and beside other windows, and guides show where it will land while you drag. A pinned window stays over the preview after the menu closes, at the size it had in the menu. A window grows with its content up to the height you give it and scrolls beyond that. Windows fade in and out when they open and close. PlayPort remembers which windows are open or pinned, and where they are, in `layout.json` beside the default profile. After a divider, the camera icon saves a screenshot and the last icon toggles fullscreen. An open window's icon is marked by a green bar. The menu scales with the preview window. **Home screen** returns to setup while the preview stays active, where the **Signal** page also inspects the active stream. Double-click the preview to toggle fullscreen, also while the menu is open. Choose **Fit**, **Stretch**, **1:1 pixels** or **Integer scale** in the **Display** window of the menu. **Fit** keeps the aspect ratio, **Stretch** fills the whole window, **1:1 pixels** centers and crops the image when the window is smaller than the video, and **Integer scale** uses the largest whole multiple of the picture that fits, so every line is the same height and scrolling does not shimmer. In a window smaller than the picture it fits instead. The pointer hides after two seconds without movement over the preview and reappears when moved. While a preview is showing, PlayPort keeps the display from dimming or sleeping, since playing with only a controller sends no input the system notices.

The **Display** window also shapes the picture. **Aspect ratio** keeps the shape the input reports or forces **4:3**, **16:9** or **8:7**, which gives SNES and other 256 × 224 games square pixels. **Overscan crop** removes up to a quarter of the picture from each edge, for the black borders and noise older consoles send at the sides. One slider crops both sides and another the top and bottom. Click the link icon to crop each side on its own. While the pointer is over the crop controls, the preview shows the whole frame, shades what will be removed, and outlines what remains. The forced ratio applies to what remains. **Deinterlacing** is for PlayStation 2, GameCube and Wii games in 480i, which capture APIs deliver as woven frames that show combing on moving edges. **Blend** mixes both fields into a steady picture. **Bob** shows each field on its own, the second half a frame after the first, which doubles the motion rate with no added latency. If the picture shakes with **Bob**, turn on **Bottom field first**. The **Picture** window sets brightness, contrast, saturation and gamma. **Restore defaults** returns all four to neutral, and double-clicking a slider resets just that one. HDR previews ignore these color adjustments. **Restore defaults** in the **Display** window resets the scale, aspect ratio, crop and deinterlacing, and in the **Filters** window it resets the settings of the chosen filter. The profile remembers all of these settings.

Press **F12** or click the camera icon to save the current frame as a PNG in `Pictures/PlayPort` in your home folder. A notice shows where it was saved. Without a filter, or with **Sharpen**, the screenshot has the source's visible lines at the displayed shape, so a 480-line 4:3 picture saves as 640 × 480. With the CRT filter it is the picture as it appears in the window. Turn off **Apply to screenshots** in the **Filters** window to save the picture without the filter. Screenshots are not available for HDR previews.

The **Performance** window shows the frame rate, a graph of the time between shown frames with a line at the expected interval, the average and worst frame time in the last second, the capture latency from a frame's arrival to its hand-off to the GPU, and lost frames. Lost frames were dropped by the capture or replaced by a newer frame before being shown. Pinned, it shrinks to the frame rate and the graph and stays in a corner over the game.

The **Filters** window applies one filter at a time to the picture: **None**, **CRT** or **Sharpen**. Each filter keeps its own settings, so switching between them loses nothing, and **Restore defaults** resets only the chosen one. **Sharpen** restores detail that capture scaling softened, which suits HD consoles. It steepens soft edges but never pushes a pixel past its neighbours, so edges gain no bright or dark halo. **Strength** sets how much, and `--sharpen 0-100` starts a preview with it. Profiles from before the **Filters** window keep their CRT settings.

The **CRT** filter simulates a tube display with scanlines, a phosphor mask and, for **Tube TV**, curved glass. Choose the display type: **Arcade monitor** is flat and sharp with an aperture grille, **Tube TV** adds a slot mask, curvature and glow, and **Studio monitor** has the strongest scanlines. Capture devices often deliver a 240-line game already scaled to 480, 720 or 1080 lines, so **Scanlines** sets how many lines the beam draws. **Automatic** uses half of a 480 or 576-line input and 240 lines for HD inputs. Choose **480** for PlayStation 2, GameCube, Dreamcast or Wii. Each simulated pixel is the average of the captured pixels under it, and bright areas glow into their surroundings. **Pixels per line** sets how many picture elements each line has: **Automatic** keeps the source's shape, while 256, 320, 512 and 640 match the widths consoles drew, so each game pixel becomes one phosphor dot. **Signal** simulates the connection: **RGB** keeps colors clean, **S-Video** softens color slightly, and **Composite** blurs the picture and lets color bleed past edges, as NTSC televisions did. **Rolling scan** draws each frame over several display refreshes, the way a CRT beam sweeps the screen: each line glows right after the beam passes and then goes dark, so motion looks as sharp as on a tube. It needs a display that refreshes at least twice per video frame, such as 120 Hz for 60 fps. The more refreshes per frame, the sharper the motion. PlayPort takes a new captured frame at the start of each cycle, which can add up to one frame of latency, and redraws on every refresh while the scan runs. The refreshes of one cycle add up to the original brightness. The scan pauses while the menu is open. **Fine tuning** adjusts the chosen display: how dark the scanline gaps are, how strongly the phosphor mask shows, softer or sharper pixels, the glow around bright areas, and, for **Tube TV**, how much the glass curves. **Reset** returns them to the display's own look, and **Restore defaults** resets every CRT option. The profile remembers the filter settings. Use `--crt arcade|tube|pvm`, `--crt-signal rgb|s-video|composite` and `--crt-scan` to start a preview with them. The rolling scan follows the idea of the Blur Busters CRT Beam Simulator by Mark Rejhon and Timothy Lottes. HDR previews are shown without filters. The shader is written from the ideas in Timothy Lottes' public domain CRT shader.

## macOS package

On a Mac with the Xcode command-line tools installed, install both Rust targets and build the universal disk image.

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
sh packaging/macos/package.sh
```

Open `target/dist/playport-v<version>-macos-universal.dmg` and drag `PlayPort.app` to Applications. The bundle supports Apple Silicon and Intel. macOS requests camera and microphone permission when the corresponding input is opened. Run this command after copying the bundle to Applications to check synthetic video.

```sh
open -n -W /Applications/PlayPort.app --args --synthetic nv12 --seconds 5 --report "$PWD/playport.txt"
```

The macOS bundle uses an ad hoc signature. Developer ID signing and notarization are pending. [Distributing software on macOS](https://developer.apple.com/macos/distribution/)

## Windows x64 package

On Windows with the Windows SDK, the MSVC build tools, and Python 3 installed, build the portable executable.

```powershell
rustup target add x86_64-pc-windows-msvc
python packaging/windows/package.py
```

Open `target/dist/playport-v<version>-windows-x64.exe` directly. Double-clicking opens the preview configuration window. The unsigned executable targets Windows 11 x64 with D3D12 and Media Foundation. Install the Microsoft x64 redistributable if the MSVC runtime is missing. [Visual C++ Redistributable](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist)

### Windows diagnostics logs

PlayPort starts with file logging disabled. Turn on **Record diagnostics log** on the **Startup** page of the home screen. The setting takes effect immediately and is remembered across launches. Turning it off closes the current log and keeps the file on disk.

PlayPort writes a `playport-<timestamp>-<pid>.log` beside the executable while logging is enabled. If that folder is unwritable, it uses `%LOCALAPPDATA%\PlayPort`. Use **Copy diagnostics log path** to find the log created most recently in the current run.

When reporting a black preview, enable logging and reopen PlayPort. Reproduce the issue, leave the preview open for at least 10 seconds, then close the app and attach that session's log. The log includes the selected device and negotiated video mode, sampled Media Foundation callbacks and buffer layouts, rejected-frame reasons, signal changes, and rendering and audio diagnostics. It contains device names and technical metadata. PlayPort writes the log locally without recording video or audio.

Run this command from the download folder to check synthetic YUY2 and save a report. Replace `<version>` with the version in the filename. `-Wait` keeps PowerShell waiting for the graphical process to exit.

```powershell
Start-Process -FilePath '.\playport-v<version>-windows-x64.exe' -ArgumentList '--synthetic yuy2 --seconds 5 --report playport.txt' -Wait
```

## Releases

To use a newer version, download the disk image for macOS or the portable executable for Windows. [GitHub Releases](https://github.com/coelhomarcus/playport/releases)

The **Build and release** workflow validates the version, builds both packages, runs native tests, and uploads the packages as CI artifacts. Push an annotated tag matching the package version to publish the Windows executable, macOS disk image, and `SHA256SUMS`. The tag annotation supplies the release notes. Use Conventional Commits in English.

## Monitor audio

```sh
cargo run --release --locked -- --list-audio
cargo run --release --locked -- --capture 0 0 --audio-input default --audio-output default
```

Audio starts disabled. Specify an input or output to enable monitoring. Use the IDs from `--list-audio` to select specific devices, or use `default` for the system default. macOS may request microphone permission. The monitor accepts mono or stereo PCM, can duplicate mono to stereo, and resamples between native rates from 8 to 192 kHz.

Audio uses adaptive resampling to follow the output clock. `--audio-bypass` disables resampling and rate correction and requires matching native rates. To calibrate A/V alignment, measure a synchronized flash and click at the display and audio output. If the sound arrives 30 ms before the image, set **Delay** in the menu's **Audio** window to 30 ms, or start with `--audio-delay-ms 30`, and measure again. The delay can range from 0 to 200 ms within the available queue capacity for the device pair. Audio restarts briefly half a second after the slider stops, and the profile remembers the delay. **Restore defaults** sets it back to 0.

With audio configured, **O** switches output when `--audio-alternate ID` is set. `--audio-muted` keeps callbacks and the queue running with silent output. `--audio-exercise` automates activation, reopening or switching outputs, a simulated failure, and recovery. Use `--seconds 24 --report audio.txt` to record the transitions.

Press **Esc** to access **Volume** and **Mute** in the preview menu. **M** toggles mute. Volume ranges from 0 to 100% and affects audio monitored by PlayPort. Use `--audio-volume` and `--audio-muted` to set the initial values from the command line. In a profile preview, the app saves volume and mute settings when the window closes.

## Diagnostics

The preview uses 8-bit NV12, YUY2, or UYVY, or MJPEG when the driver supplies it. It accepts one complete JPEG image per sample and decodes it to RGBA8 before upload. Run `cargo run --release --locked -- --synthetic mjpeg --seconds 20 --report mjpeg.txt` to exercise that path. The report includes decoding latency and counts of successful and failed decodes. MJPEG validation with capture hardware is pending.

PlayPort checks resolution, format, and sample layout. A raw layout change stops capture and reports the error. A JPEG decoding error drops the affected sample. SDR preview uses nearest-neighbor sampling. For 8-bit YUV with missing metadata, PlayPort uses limited range and uses BT.601 through 576 lines or BT.709 above that. The report identifies the inferred values.

`--preview-p010` enables experimental P010 upload capture. The mode must specify BT.709 primaries and matrix, the nominal range, and an SDR transfer function. The window uses an 8-bit SDR surface by default. `--sdr-surface-10bit` requires an RGB10A2 sRGB surface and reports an error if the combination is unavailable. Physical P010 capture validation is pending.

```sh
cargo run --release --locked -- --synthetic p010 --sdr-surface-10bit --seconds 10 --report p010.txt
```

`--synthetic hdr-pq` displays limited-range P010 on an RGB10A2 surface with explicit BT.2100 PQ. The signal encodes grayscale steps from 0 to 1,000 cd/m² and BT.2020 color patches. `--synthetic hdr-hlg` generates a scene-relative light pattern on a BT.2100 HLG surface. In the HDR window, double-click toggles fullscreen and **Esc** leaves it. The report records the applied color space and the HDR data returned by the system.

On a backend with a PQ surface, `--hlg-to-pq` converts an HLG source to PQ using the BT.2100 reference display at 1,000 cd/m² peak luminance, 0 cd/m² black, and gamma 1.2. Request the conversion explicitly. [ITU-R BT.2100 recommendation](https://www.itu.int/rec/R-REC-BT.2100)

```sh
cargo run --release --locked -- --synthetic hdr-pq --seconds 12 --report hdr-pq.txt
cargo run --release --locked -- --synthetic hdr-hlg --seconds 10 --report hdr-hlg.txt
cargo run --release --locked -- --synthetic hdr-hlg --hlg-to-pq --seconds 10 --report hlg-to-pq.txt
```

For capture, `--capture-hdr pq` and `--capture-hdr hlg` enable experimental preview of limited-range P010 modes with BT.2020 primaries, a BT.2020 NCL matrix, and the matching transfer function. Use `--list` to find an HDR mode. To receive HLG and display PQ, combine `--capture-hdr hlg --hlg-to-pq`. HDR capture uses upload and awaits validation with HDMI capture hardware. Static mastering metadata and panel luminance also need validation.

The report records the requested and negotiated modes, the first submitted sample's timestamp and strides, frame counts, drops, copied bytes, window occlusion, and stage percentiles. IOSurface reports also include import and retention times and peak retained images. Queue completion callbacks record GPU completion. Physical scanout and end-to-end latency require external measurement.

After two seconds without frames, the preview displays **No video signal**. If samples arrive without producing valid frames, it displays **No recent valid frames** and the first recorded rejection reason when available. The report records that reason as `first_invalid_frame`. The preview also flags repeated timestamps and, on upload paths, an unchanged image. A static scene can cause the unchanged-image notice. State changes appear in the report and window title.

```sh
cargo run --release --locked -- --synthetic signal --seconds 17 --report signal.txt
```

With audio running, the report includes both native rates, clock drift and correction in ppm, ring occupancy, configured delay, discontinuities, and recoveries. For a long run, use `--seconds 3600 --report clocks.txt`. The report samples occupancy after an output callback at roughly one-minute intervals.

- [OBS research](docs/research/obs.md) and [Veyra research](docs/research/veyra.md)
- [Backend comparison](docs/research/comparison.md) and [architecture decisions](docs/architecture/decisions.md)
- [Compatibility matrix and test protocol](docs/compatibility.md)
