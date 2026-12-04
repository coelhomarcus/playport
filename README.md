# PlayPort

<img src="assets/playport-logo.png" alt="PlayPort phosphor-green P with a play symbol" width="144">

PlayPort is a capture-card preview and diagnostics app for Windows and macOS. The [original technical plan](docs/plans/playport-original-technical-plan.md) defines the project phases. The [validation log](docs/validation.md) records the tested configurations and results.

## Build and run

Install Rust through `rustup`. The repository pins the toolchain and includes `Cargo.lock`. On macOS, install the SDK through Xcode or the Command Line Tools. On Windows x64, use Rust MSVC with the Windows SDK and the C++ build tools.

```sh
cargo run --release --locked
```

The menu uses a green VHS on-screen display and an embedded Departure Mono pixel font. Use the up and down arrows and Enter, or click a menu item. Open **Set up video** to choose the input, resolution and frame rate. **Advanced format** lists the pixel formats and color variants available for that combination. Longer option lists include a filter. Use **Set up audio** to enable monitoring and select an input and output. **Open preview** saves the profile after the app submits its first frame. In **Startup options**, enable **Reopen this preview at startup** to restore the profile on the next launch. If the saved mode is unavailable, the app returns to device selection.

Use the language button in the upper-right corner of the home screen to switch between English and Brazilian Portuguese. PlayPort remembers the language across launches.

Use `--setup` to open device selection even when a profile is set to reopen automatically. To keep different profiles, configure with `--setup --profile profile.json` and launch with `--profile profile.json`. The default profile is `~/Library/Application Support/PlayPort/profile.json` on macOS and `%LOCALAPPDATA%\PlayPort\profile.json` on Windows. The diagnostics commands also accept device and mode indices.

In a preview, press **Esc** and select **Change video input**. You can also press **C** and choose **Set up video** on the home screen. PlayPort checks for connected inputs. Choose the new device or mode and select **Apply changes** on the same screen. If you connect an input while this screen is open, select **Refresh devices** to list it. **Back to preview** on the home screen discards pending edits.

If the video input disconnects, the preview goes black and PlayPort tries to reopen the same device and mode every second. Audio keeps its current session. Press **C** to choose a different input while waiting. If the device returns without the saved mode, PlayPort opens device selection and displays the error.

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

The preview uses the full window. Press **Esc** or right-click to open or close the centered menu over the video. Clicking outside the menu also closes it. Adjust scaling, fullscreen and monitor volume directly in the menu. **Home screen** returns to setup while the preview stays active. Choose **Shortcuts** on the home screen for the key and mouse bindings, or **Signal details** to inspect the active stream. Double-click the preview or press **F11** to toggle fullscreen. The **Image scale** dropdown offers **Fit to window**, **1:1 pixels**, and **Stretch**. Fit preserves the display aspect ratio. 1:1 centers the image at native pixel size and crops it when the window is smaller. Stretch scales each axis independently to fill the entire window. Press **1** to switch to 1:1 or return from 1:1 to Fit. The pointer hides after two seconds without movement over the preview and reappears when moved.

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

PlayPort starts with file logging disabled. Turn on **Record diagnostics log** in **Startup options** on the home screen. The setting takes effect immediately and is remembered across launches. Turning it off closes the current log and keeps the file on disk.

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

Audio uses adaptive resampling to follow the output clock. `--audio-bypass` disables resampling and rate correction and requires matching native rates. To calibrate A/V alignment, measure a synchronized flash and click at the display and audio output. If the sound arrives 30 ms before the image, add `--audio-delay-ms 30` and measure again. The delay can range from 0 to 200 ms within the available queue capacity for the device pair.

With audio configured, **A** toggles monitoring, **R** reopens the same devices, and **O** switches output when `--audio-alternate ID` is set. `--audio-muted` keeps callbacks and the queue running with silent output. `--audio-exercise` automates activation, reopening or switching outputs, a simulated failure, and recovery. Use `--seconds 24 --report audio.txt` to record the transitions.

Press **Esc** to access **Volume** and **Mute** in the preview menu. **M** toggles mute. Volume ranges from 0 to 100% and affects audio monitored by PlayPort. Use `--audio-volume` and `--audio-muted` to set the initial values from the command line. In a profile preview, the app saves volume and mute settings when the window closes.

## Diagnostics

The preview uses 8-bit NV12, YUY2, or UYVY, or MJPEG when the driver supplies it. It accepts one complete JPEG image per sample and decodes it to RGBA8 before upload. Run `cargo run --release --locked -- --synthetic mjpeg --seconds 20 --report mjpeg.txt` to exercise that path. The report includes decoding latency and counts of successful and failed decodes. MJPEG validation with capture hardware is pending.

PlayPort checks resolution, format, and sample layout. A raw layout change stops capture and reports the error. A JPEG decoding error drops the affected sample. SDR preview uses nearest-neighbor sampling. For 8-bit YUV with missing metadata, PlayPort uses limited range and uses BT.601 through 576 lines or BT.709 above that. The report identifies the inferred values.

`--preview-p010` enables experimental P010 upload capture. The mode must specify BT.709 primaries and matrix, the nominal range, and an SDR transfer function. The window uses an 8-bit SDR surface by default. `--sdr-surface-10bit` requires an RGB10A2 sRGB surface and reports an error if the combination is unavailable. Physical P010 capture validation is pending.

```sh
cargo run --release --locked -- --synthetic p010 --sdr-surface-10bit --seconds 10 --report p010.txt
```

`--synthetic hdr-pq` displays limited-range P010 on an RGB10A2 surface with explicit BT.2100 PQ. The signal encodes grayscale steps from 0 to 1,000 cd/m² and BT.2020 color patches. `--synthetic hdr-hlg` generates a scene-relative light pattern on a BT.2100 HLG surface. The HDR window uses **F11**, **Esc**, and **1** for the preview controls. The report records the applied color space and the HDR data returned by the system.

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
