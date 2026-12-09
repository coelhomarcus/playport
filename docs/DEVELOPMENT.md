# Development

How to build PlayPort, run its diagnostics, and package a release. For using the app, see the [usage guide](USAGE.md).

## Build and run

PlayPort builds only for Windows x64. Install these once, for example with `winget`:

- Rust through `rustup` (`winget install Rustlang.Rustup`). The repository pins the toolchain in `rust-toolchain.toml` and includes `Cargo.lock`, so the first `cargo` command installs the right version.
- The Visual Studio Build Tools with the **Desktop development with C++** workload, which brings the MSVC compiler and the Windows SDK (`winget install Microsoft.VisualStudio.2022.BuildTools --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"`).
- Python 3, only to build the release package (`winget install Python.Python.3.13`).

```powershell
cargo run --release --locked
```

```powershell
cargo build --release --locked
cargo run --release --locked -- --list
cargo run --release --locked -- --synthetic nv12 --seconds 20 --report synthetic.txt
cargo run --release --locked -- --synthetic reconnect --seconds 9 --report reconnect.txt
```

PlayPort is a windowed program, so PowerShell waits for it and keeps its output only when the output is piped. Run the executable directly with `| Out-Host`, or with `Start-Process -Wait` as shown under the package below. The listings use `×` and `·`. Windows PowerShell 5.1 decodes piped output with the console's OEM code page and garbles them. Run `[Console]::OutputEncoding = [Text.Encoding]::UTF8` first, or use PowerShell 7.

To open a physical source, use the device and mode indices from `--list`. Entries marked unavailable are outside the current capture support.

```powershell
cargo run --release --locked -- --capture 0 0 --seconds 20 --report capture.txt
```

To check shader output on a Direct3D 12 adapter, run `cargo test --locked -- --include-ignored --test-threads=1`. Two of those tests need more than the adapter: the HEVC recording test needs a graphics card that encodes HEVC, and the clipboard test replaces what is on the clipboard with a small red picture. The report's `renderer=` line names the present mode in use, `FIFO`, or `Immediate` with `--vrr`. The synthetic mode accepts `nv12`, `yuy2`, `uyvy`, `mjpeg`, and `p010`. Use `--hide-controls` to disable the preview menu during measurements. The window stays open until closed when `--seconds` is omitted.

## Audio from the command line

```powershell
cargo run --release --locked -- --list-audio
cargo run --release --locked -- --capture 0 0 --audio-input default --audio-output default
```

Audio starts disabled. Specify an input or output to enable monitoring. Use the IDs from `--list-audio` to select specific devices, or use `default` for the system default. The monitor accepts mono or stereo PCM, can duplicate mono to stereo, and resamples between native rates from 8 to 192 kHz.

Audio uses adaptive resampling to follow the output clock. `--audio-bypass` disables resampling and rate correction and requires matching native rates. To calibrate A/V alignment, measure a synchronized flash and click at the display and audio output. If the sound arrives 30 ms before the image, set **Delay** in the menu's **Audio** window to 30 ms, or start with `--audio-delay-ms 30`, and measure again. The delay can range from 0 to 200 ms within the available queue capacity for the device pair. Audio restarts briefly half a second after the slider stops, and the profile remembers the delay. **Restore defaults** sets it back to 0.

With audio configured, **O** switches output when `--audio-alternate ID` is set. `--audio-muted` keeps callbacks and the queue running with silent output. `--audio-exercise` automates activation, reopening or switching outputs, a simulated failure, and recovery. Use `--seconds 24 --report audio.txt` to record the transitions.

## Diagnostics

The preview uses 8-bit NV12, YUY2, or UYVY, or MJPEG when the driver supplies it. It accepts one complete JPEG image per sample and decodes it to RGBA8 before upload. Run `cargo run --release --locked -- --synthetic mjpeg --seconds 20 --report mjpeg.txt` to exercise that path. The report includes decoding latency and counts of successful and failed decodes. MJPEG validation with capture hardware is pending.

PlayPort checks resolution, format, and sample layout. A raw layout change stops capture and reports the error. A JPEG decoding error drops the affected sample. SDR preview uses nearest-neighbor sampling. For 8-bit YUV with missing metadata, PlayPort uses limited range and uses BT.601 through 576 lines or BT.709 above that. The report identifies the inferred values.

`--preview-p010` enables experimental P010 upload capture. The mode must specify BT.709 primaries and matrix, the nominal range, and an SDR transfer function. The window uses an 8-bit SDR surface by default. `--sdr-surface-10bit` requires an RGB10A2 sRGB surface and reports an error if the combination is unavailable. Physical P010 capture validation is pending.

```powershell
cargo run --release --locked -- --synthetic p010 --sdr-surface-10bit --seconds 10 --report p010.txt
```

`--synthetic hdr-pq` displays limited-range P010 on an RGB10A2 surface with explicit BT.2100 PQ. The signal encodes grayscale steps from 0 to 1,000 cd/m² and BT.2020 color patches. `--synthetic hdr-hlg` generates a scene-relative light pattern on a BT.2100 HLG surface. In the HDR window, double-click toggles fullscreen and **Esc** leaves it. The report records the applied color space and the HDR data returned by the system.

On a backend with a PQ surface, `--hlg-to-pq` converts an HLG source to PQ using the BT.2100 reference display at 1,000 cd/m² peak luminance, 0 cd/m² black, and gamma 1.2. Request the conversion explicitly. [ITU-R BT.2100 recommendation](https://www.itu.int/rec/R-REC-BT.2100)

```powershell
cargo run --release --locked -- --synthetic hdr-pq --seconds 12 --report hdr-pq.txt
cargo run --release --locked -- --synthetic hdr-hlg --seconds 10 --report hdr-hlg.txt
cargo run --release --locked -- --synthetic hdr-hlg --hlg-to-pq --seconds 10 --report hlg-to-pq.txt
```

For capture, `--capture-hdr pq` and `--capture-hdr hlg` enable experimental preview of limited-range P010 modes with BT.2020 primaries, a BT.2020 NCL matrix, and the matching transfer function. Use `--list` to find an HDR mode. To receive HLG and display PQ, combine `--capture-hdr hlg --hlg-to-pq`. HDR capture uses upload and awaits validation with HDMI capture hardware. Static mastering metadata and panel luminance also need validation.

The report records the requested and negotiated modes, the first submitted sample's timestamp and strides, frame counts, drops, copied bytes, window occlusion, and stage percentiles. Queue completion callbacks record GPU completion. Physical scanout and end-to-end latency require external measurement.

After two seconds without frames, the preview displays **No video signal**. If samples arrive without producing valid frames, it displays **No recent valid frames** and the first recorded rejection reason when available. The report records that reason as `first_invalid_frame`. The preview also flags repeated timestamps and, on upload paths, an unchanged image. A static scene can cause the unchanged-image notice. State changes appear in the report and window title.

```powershell
cargo run --release --locked -- --synthetic signal --seconds 17 --report signal.txt
```

With audio running, the report includes both native rates, clock drift and correction in ppm, ring occupancy, configured delay, discontinuities, and recoveries. For a long run, use `--seconds 3600 --report clocks.txt`. The report samples occupancy after an output callback at roughly one-minute intervals.

## Windows x64 package

On Windows with the Windows SDK, the MSVC build tools, and Python 3 installed, build the executable.

```powershell
rustup target add x86_64-pc-windows-msvc
python packaging/windows/package.py
```

Open `target/dist/playport-v<version>-windows-x64.exe` directly. Double-clicking opens the preview configuration window. The unsigned executable targets Windows 11 x64 with D3D12 and Media Foundation. `.cargo/config.toml` links the MSVC runtime statically, so it needs no Visual C++ Redistributable.

### Installer and updates

Releases ship a [Velopack](https://velopack.io) installer. It installs per user in `%LOCALAPPDATA%\PlayPort.App`, without administrator rights, and adds Start menu and desktop shortcuts and an entry in **Installed apps**. The install folder is kept apart from `%LOCALAPPDATA%\PlayPort`, where profiles and settings live, because uninstalling removes the install folder. `src/update.rs` checks the GitHub Releases feed, downloads full or delta packages in the background, and installs them when PlayPort exits.

To build the installer locally, install the .NET 8 SDK and `vpk` at the version of the `velopack` crate in `Cargo.toml`, then pass `--installer`:

```powershell
dotnet tool install -g vpk --version 1.2.161
python packaging/windows/package.py --installer
```

`target/dist/velopack` then holds `PlayPort.App-win-Setup.exe`, the self-updating `PlayPort.App-win-Portable.zip`, the update packages and the `releases.win.json` feed. Fetch the latest release into that folder first with `vpk download github --repoUrl https://github.com/coelhomarcus/playport --outputDir target/dist/velopack` to also build a delta package. Keep `velopack` and `vpk` on the same version when updating either.

The installer and the executable are unsigned. Windows SmartScreen warns on the first download of the installer until it gains reputation: choose **More info**, then **Run anyway**. Updates are downloaded by PlayPort itself, not by a browser, so they install without that warning. Each package is checked against the SHA-256 in the feed served from GitHub over HTTPS.

Run this command from the download folder to check synthetic YUY2 and save a report. Replace `<version>` with the version in the filename. `-Wait` keeps PowerShell waiting for the graphical process to exit.

```powershell
Start-Process -FilePath '.\playport-v<version>-windows-x64.exe' -ArgumentList '--synthetic yuy2 --seconds 5 --report playport.txt' -Wait
```

## Releases

The **Build and release** workflow validates the version, checks formatting, runs the tests on Windows, builds the executable and the installer, installs, runs and uninstalls it, and uploads both as CI artifacts. Push an annotated tag matching the package version to publish a release: the workflow builds delta packages against the previous release, and `vpk upload github` uploads the installer, the portable zip, the update packages and the `releases.win.json` feed that installed copies read to a release draft. The tag annotation supplies the release notes, embedded in the update package too, and `SHA256SUMS` covers the new files. Both are added while the release is still a draft, and only then is it published: the repository makes published releases immutable, so nothing can be attached afterwards. Use Conventional Commits in English.

## Plans and research

The [original technical plan](plans/playport-original-technical-plan.md) defines the project phases, and the [compatibility matrix](compatibility.md) records what still needs testing on hardware.

- [OBS research](research/obs.md) and [Veyra research](research/veyra.md)
- [Backend comparison](research/comparison.md) and [architecture decisions](architecture/decisions.md)
- [Compatibility matrix and test protocol](compatibility.md)
