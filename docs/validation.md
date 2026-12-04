# Validation of the video prototype

Local tests on December 3, 2026 used an arm64 release build on an M1 Mac with macOS 26.6.2, SDK 26.5, and Rust 1.99.0. The window used Metal via wgpu 30.0.2, Bgra8Unorm, FIFO, and a requested frame latency of one. The application permits one GPU submission in flight. Short runs include startup and shutdown.

## Capture and presentation on macOS

| Source | Duration | Received / submitted | Replaced in mailbox | Arrival → submission p50 / p95 / p99 (ms) |
| --- | ---: | ---: | ---: | --- |
| [Camera 1280×720 NV12, 30 fps](validation/facetime-720p30.txt) | 20 s | 602 / 599 | 2 | <0.875 / <2.500 / <2.625 |
| [Camera 640×480 NV12, 30 fps](validation/facetime-480p30.txt) | 15 s | 450 / 425 | 24 | <0.500 / <1.750 / <1.875 |
| [Synthetic NV12 1280×720, 60 fps, visible bar](validation/synthetic-nv12.txt) | 20 s | 1202 / 1198 | 3 | <13.875 / <16.250 / <17.000 |
| [Synthetic NV12 1280×720, 60 fps, hidden toolbar](validation/synthetic-nv12-hidden.txt) | 20 s | 1202 / 1198 | 3 | <10.250 / <12.500 / <13.375 |
| [Synthetic YUY2 1280×720, 60 fps](validation/synthetic-yuy2.txt) | 12 s | 721 / 717 | 3 | <11.625 / <13.750 / <14.375 |
| [Synthetic UYVY 1280×720, 60 fps](validation/synthetic-uyvy.txt) | 12 s | 721 / 718 | 2 | <10.375 / <13.625 / <14.750 |

Both FaceTime modes were [enumerated](validation/avfoundation-modes.txt) and confirmed after opening. Samples used limited range, with BT.709 and a 1280-byte stride at 720p and BT.601 and a 640-byte stride at 480p. A resolution preset, native output, and a configuration lock during capture made 480p available. The first attempt was rejected because the driver kept 720p. The initial 15-second 480p run recorded 24 mailbox replacements. The later 30-second comparison follows below.

At 720p30, p95 was below 0.625 ms for the callback, 0.500 ms for plane copying, 0.875 ms for the upload call, and 5.875 ms from arrival to observed GPU completion. The histogram buckets are 0.125 ms wide. Measurement begins at callback entry. Processing before the callback and the instant the pixel becomes visible require separate measurement.

The two 60 fps synthetic NV12 runs used the same surface for the toolbar and video, with equal upload and submission counts. The p95 surface wait was below 11.875 ms with the toolbar visible and 10.625 ms with it hidden. Isolating the control overhead requires repeat runs with controlled refresh rate, phase, and load.

## Comparison of NV12 capture by IOSurface

The comparison alternated `--video-path upload` and `--video-path iosurface` on the same M1 Mac in the same FIFO window with the toolbar visible. At 720p30 each path ran for 45 seconds three times, with the order reversed in the second pair. At 480p30 each path ran once for 30 seconds. Runs include capture startup and shutdown. The first run coincided with compilation checks and local tests.

| Mode | Run and path | Received / submitted | Replaced in mailbox | Arrival → submission p50 / p95 / p99 (ms) |
| --- | --- | ---: | ---: | --- |
| 720p30 | [1 · upload](validation/iosurface/720-1-upload.txt) | 1356 / 1348 | 7 | <1.625 / <2.500 / <5.000 |
| 720p30 | [1 · IOSurface](validation/iosurface/720-1-iosurface.txt) | 1355 / 1271 | 83 | <1.125 / <14.250 / <17.000 |
| 720p30 | [2 · upload](validation/iosurface/720-2-upload.txt) | 1357 / 1350 | 6 | <2.125 / <4.000 / <7.750 |
| 720p30 | [2 · IOSurface](validation/iosurface/720-2-iosurface.txt) | 1359 / 1349 | 9 | <1.125 / <3.750 / <9.000 |
| 720p30 | [3 · upload](validation/iosurface/720-3-upload.txt) | 1353 / 1350 | 2 | <2.500 / <2.750 / <3.125 |
| 720p30 | [3 · IOSurface](validation/iosurface/720-3-iosurface.txt) | 1352 / 1350 | 1 | <1.500 / <1.625 / <1.750 |
| 480p30 | [1 · upload](validation/iosurface/480-1-upload.txt) | 901 / 900 | 0 | <1.750 / <2.000 / <2.125 |
| 480p30 | [1 · IOSurface](validation/iosurface/480-1-iosurface.txt) | 903 / 900 | 2 | <1.375 / <1.500 / <1.625 |

At 720p30, p95 plane import time stayed below 0.375 ms in all three runs. PlayPort recorded zero pixel copies or uploads on the IOSurface path. Each 45-second upload run copied about 1.87 GB and uploaded about 1.86 GB to textures. Peak retention was three IOSurface images. The app released all images at shutdown, and AVFoundation reported zero drops due to buffer exhaustion.

The IOSurface run with 83 replacements had a p95 drawable wait below 12.875 ms. The other five 720p30 runs ranged from 0.125 to 0.250 ms. Upload remains the default because its p95 varied less between runs. Repeat the IOSurface comparison with external capture cards. The current percentiles end at submission or observed GPU completion. Display latency is pending.

At 480p30, both paths submitted 900 frames. The 30-second upload run recorded zero mailbox replacements, and the IOSurface run recorded two.

To repeat a round, use the index as shown by `--list` and alter the paths.

```sh
target/release/playport --capture 0 0 --video-path upload --seconds 45 --report 720-upload.txt
target/release/playport --capture 0 0 --video-path iosurface --seconds 45 --report 720-iosurface.txt
```

## Automated checks

- Rustfmt and Clippy passed on Apple Silicon. Windows x64 MSVC passed cross-target Clippy, and macOS Intel passed the x86_64 build check.
- Four tests passed on Mac. CPU tests checked rational FPS and rejected truncated planes. The GPU test read back pixels for three layouts in full and limited range, with UNORM and sRGB output and a tolerance of two 8-bit RGB codes.
- The interoperability test created a synthetic NV12 CVPixelBuffer backed by IOSurface and imported both planes through CVMetalTextureCache on the same MTLDevice as wgpu. It used the live-capture importer and checked vertical orientation, channel order, and release at observed GPU completion.
- The macOS release build ran the synthetic preview, enumerated the integrated camera, negotiated both modes, and wrote local reports. The built-in camera validated AVFoundation. The HDMI capture matrix is pending.

To repeat the checks on your Mac, run the commands below.

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked -- --include-ignored
cargo build --release --locked
target/release/playport --list
target/release/playport --capture 0 0 --seconds 20 --report camera-720p.txt
target/release/playport --capture 0 1 --seconds 15 --report camera-480p.txt
target/release/playport --synthetic nv12 --seconds 20 --report nv12.txt
target/release/playport --synthetic nv12 --seconds 20 --hide-controls --report nv12-toolbar-hidden.txt
```

## Phase 2 — Independent audio

The tests used the built-in FaceTime HD camera on the M1 Mac, with NV12 720p30 upload and the toolbar visible. Audio input was the built-in 48 kHz microphone. Outputs were the built-in speakers and the Microsoft Teams Audio virtual endpoint. The monitor output was muted while callbacks continued to consume PCM.

| Run | Duration | Submitted video frames | Arrival → submission p50 / p95 / p99 (ms) | Longest interval between submissions (ms) |
| --- | ---: | ---: | --- | ---: |
| [Audio Off](validation/audio/video-only.txt) | 22 s | 659 | <1.625 / <2.500 / <2.750 | 37.267 |
| [Active Audio](validation/audio/audio-steady.txt) | 22 s | 659 | <2.500 / <2.875 / <3.625 | 40.126 |
| [Activation, exchange and recovery](validation/audio/audio-transitions.txt) | 22 s | 659 | <2.500 / <2.750 / <3.750 | 40.272 |
| [Unavailable Output](validation/audio/audio-unavailable.txt) | 7 s | 209 | <2.500 / <2.750 / <3.625 | 36.519 |

The exercise enabled audio, switched from the built-in output to a virtual endpoint, injected a disconnection, reopened the route, disabled audio, and enabled it again. Each successful opening created an audio generation with its own queue. The `video_at_audio_event_since_open_s` markers give the video submission count for each window event. These media counters are independent of the estimated audio playback time.

The three 22-second runs submitted 659 frames each. In the steady-audio run both reported buffers were 512 frames, and the ring limit was 2,048 frames, or about 42.667 ms. The ring recorded zero underruns or overflows, and the backend reported two xruns. The transition exercise recorded one ring overflow. With the output unavailable, video continued and no audio generation opened.

The suite passed with six tests, including positioning of the planes in the GPU, recovery of underrun and drop after overflow. Rustfmt and Clippy passed on the Mac and cross-checks passed to Windows x64 MSVC and macOS Intel.

In each generation, the report contains the format, the size of buffer reported by the backend, the largest observed block, the limit and occupancy of the ring in frames and milliseconds, the underruns, the overflows and the notified xruns. `audio_silence_frames` counts wait silence or lack of PCM. `audio_muted` indicates when the output also silenced the frames that were consumed. The capture and playback timestamps measure each callback in the respective stream domain.

The commands below reproduce the exercise with the devices of this test setup.

```sh
target/release/playport --list-audio
target/release/playport --capture 0 0 --seconds 22 --report video-only.txt
target/release/playport --capture 0 0 --audio-input coreaudio:BuiltInMicrophoneDevice --audio-output coreaudio:BuiltInSpeakerDevice --audio-muted --seconds 22 --report audio-steady.txt
target/release/playport --capture 0 0 --audio-input coreaudio:BuiltInMicrophoneDevice --audio-output coreaudio:BuiltInSpeakerDevice --audio-alternate coreaudio:MSLoopbackDriverDevice_UID --audio-muted --audio-exercise --seconds 22 --report audio-transitions.txt
```

Physical removal, WASAPI on Windows, and acoustic latency remain to be validated. Muted output verifies PCM consumption and recovery. Acoustic latency requires a signal and external capture.

## Phase 3 · Clocks and stability

The monitor estimates input drift relative to the output. A positive `audio_drift_ppm` means the input advances faster than its nominal rate. The sinc filter adjusts PCM consumption while video follows its own cadence. The report identifies the adaptive or bypass path, both native rates, the last media timestamp for each stream on the host clock, and the half-width of each anchor interval. CPAL's output timestamp estimates playback time. The two reported positions may come from different callbacks. [Audio decisions](architecture/decisions.md) · [CPAL output timestamp](https://docs.rs/cpal/0.18.2/cpal/struct.OutputStreamTimestamp.html)

The deterministic test simulates two 60-minute sessions at native rates of 48 and 44.1 kHz with independent clocks, timestamp jitter, and varying queue occupancy. With a target of 512 frames, occupancy stayed within the 375 to 655 frame test bounds. Other tests inject discontinuities, convert a tone across differing callback sizes, and verify that an xrun clears filter history.

Local runs used FaceTime HD at NV12 720p30 with upload, a built-in 48 kHz microphone and output, and Steam Streaming Speakers at 44.1 kHz. The output stayed muted while PCM passed through the resampler. The transition run included four generations, a real output switch, and a simulated disconnection, submitting 748 frames in 25.154 s. The first generation recorded a backend xrun. The three generations using the virtual output rejected six audio blocks due to overflow. Video submissions continued throughout. [Transition report](validation/clock/transitions.txt)

During the continuous 180.107 s run, the 48 → 44.1 kHz route submitted 5,402 video frames at 29.99 fps, with p95 arrival-to-submission below 2.875 ms. The queue held 1,218, 1,057, 1,018, and 923 frames after output at 0, 60, 120, and 180 s. Peak occupancy was 1,939 frames against a 2,232-frame limit. Two overflows discarded 1,024 frames. There were zero underruns, xruns, or timestamp discontinuities. Estimated drift at shutdown was −28.463 ppm. RSS sampled every five seconds ranged from 54.7 to 204.0 MiB and declined over the run. [Continuous report](validation/clock/mixed-rate.txt) · [Resource samples](validation/clock/mixed-rate-resources.txt)

A later diagnostic run found the final overflow in the last input block while streams were being destroyed. The worker now signals the generation end to callbacks before destroying a stream. [Diagnostics before the adjustment](validation/clock/mixed-rate-verification.txt)

The four-generation retest recorded zero underruns, overflows, and xruns. The camera delivered 903 samples, of which 636 were submitted. The video mailbox replaced 266 samples, and the largest submission gap was 1.647 s. A separate 65-second run ended with drift of −29.176 ppm, no underruns, overflows, or xruns, and a 13.585 s video submission gap. [Transition retest](validation/clock/transitions-final.txt) · [Continuous retest](validation/clock/mixed-rate-final.txt)

The 30 ms bypass test added 1,440 frames to the 48 kHz input reserve and submitted 659 video frames in 22.029 s. The backend reported one xrun, with zero ring underruns or overflows. [Bypass with delay](validation/clock/bypass-delay.txt)

After instrumenting window occlusion, two 22-second runs submitted 660 frames each with zero seconds of occlusion. Arrival-to-submission p95 was below 2.625 ms with audio disabled and 2.750 ms with 48 → 44.1 kHz resampling active. The longest submission gaps were 52.932 and 51.698 ms, respectively. The audio run had zero underruns, overflows, and xruns. The cause of larger gaps in earlier runs remains unconfirmed. [Audio off](validation/clock/window-audio-off.txt) · [Audio on](validation/clock/window-audio-on.txt)

The ten automated tests passed, including the tests of GPU Metal. Clippy passed on the Mac Apple Silicon and on the cross target Windows x64 MSVC. Cross-check for Intel macOS also passed.

To calibrate the delay by device combination, make the test flash and click described in the matrix. Measure when both signals leave the screen and the monitor output, calculate how the audio advances and applies this positive value with `--audio-delay-ms`. Repeat the test with the setting and compare the offset at the beginning and end of the session. [Protocol for measuring](compatibility.md)

```sh
cargo test --locked -- --include-ignored
target/release/playport --capture 0 0 --audio-input coreaudio:BuiltInMicrophoneDevice --audio-output coreaudio:SteamStreamingSpeakers_UID --audio-muted --seconds 180 --report mixed-rate.txt
target/release/playport --capture 0 0 --audio-input coreaudio:BuiltInMicrophoneDevice --audio-output coreaudio:BuiltInSpeakerDevice --audio-delay-ms 30 --audio-bypass --audio-muted --seconds 22 --report bypass-delay.txt
```

## Phase 4 · MJPEG and SDR fidelity

The Metal test read back NV12, YUY2, and UYVY pixels with BT.601 or BT.709 and limited or full range. It checked black, white, red, and packed pixel order. The JPEG decoding test checked all eight SDR bars with a tolerance of three codes per channel at their centers and exercised truncated headers and mismatched dimensions. The decoded output was checked on both linear and sRGB RGBA8 render targets. Eleven tests passed, along with Clippy for Apple Silicon and Windows x64 MSVC and the macOS Intel build check.

The eight-second runs used Metal and upload on the M1 Mac with the toolbar visible. All four synthetic sources were configured for 720p60. MJPEG repeated a static test-bar frame. The reported p95 ends at GPU submission.

| Source | Received | Submitted | Submitted FPS | p95 arrival → submission |
| --- | ---: | ---: | ---: | ---: |
| [Synthetic NV12](validation/formats/synthetic-nv12.txt) | 482 | 474 | 59.10 | <5.000 ms |
| [Synthetic YUY2](validation/formats/synthetic-yuy2.txt) | 481 | 477 | 59.48 | <4.625 ms |
| [UYVY synthetic](validation/formats/synthetic-uyvy.txt) | 481 | 477 | 59.54 | <16.500 ms |
| [Synthetic MJPEG](validation/formats/synthetic-mjpeg.txt) | 481 | 477 | 59.55 | <6.375 ms |
| [FaceTime NV12 720p30](validation/formats/facetime-nv12.txt) | 242 | 238 | 29.71 | <2.125 ms |

The decoder processed 481 MJPEG images, with zero failures and p95 lower than 3.750 ms. UYVY's p95 was close to a source period on this round. The cause remains open and the comparison between formats requires repeated rounds. The MJPEG decoding time depends on the resolution, content and encoding emitted by the plate.

```sh
cargo test --locked -- --include-ignored
cargo run --release --locked -- --synthetic mjpeg --seconds 8 --report synthetic-mjpeg.txt
```

There is still a lack of MJPEG physical captures in AVFoundation and Media Foundation and orientation tests, chroma siting and colors in the HDMI chain. FaceTime camera of this test setup offers only NV12.

### Experimental P010 SDR preview

The synthetic P010 run used 720p60 color bars and a luma ramp for ten seconds on an M1 Mac with Metal. Both rounds received 601 frames with zero invalid frames. The window reported the effective surface configuration in each run.

| Surface | Submitted frames | Submitted FPS | p95 arrival → submission |
| --- | ---: | ---: | ---: |
| [BGRA8 SDR](validation/formats/p010-sdr8.txt) | 594 | 59.29 | <16.375 ms |
| [RGB10A2 sRGB](validation/formats/p010-sdr10.txt) | 598 | 59.72 | <14.500 ms |

The Metal test read back an RGB10A2 texture and compared black, white, luma, and chroma against CPU reference values for full and limited range. It distinguished consecutive luma codes with the same upper eight bits. The window tests confirm what was submitted to the compositor. The effective panel depth is still unmeasured. Thirteen tests passed, along with Clippy for Apple Silicon and Windows x64 MSVC and the macOS Intel build check.

```sh
target/release/playport --synthetic p010 --seconds 10 --report p010-sdr8.txt
target/release/playport --synthetic p010 --sdr-surface-10bit --seconds 10 --report p010-sdr10.txt
```

P010 capture still needs testing with a physical source on both platforms. The experimental preview requires explicit SDR metadata.

### Synthetic HDR PQ pattern

The 720p60 pattern produces limited-range P010 with a BT.2020 NCL matrix and ST 2084 transfer. The CPU test checks input codes for 0, 100, 203, and 1,000 cd/m² patches. The Metal test reads back RGB10A2 pixels and checks PQ codes for black, gray, and red. Fifteen tests passed, along with Apple Silicon and Windows x64 MSVC Clippy and the macOS Intel build check. [ITU-R BT.2100 recommendation](https://www.itu.int/rec/R-REC-BT.2100)

On Mac M1, the window configured RGB10A2 in BT.2100 PQ and submitted 714 of 722 frames received in 12.023 s. The execution recorded zero invalid frames and p95 arrival until submission below 6.750 ms. The system reported the EDR margin of 2.0 times the SDR at the end of the round. The effective luminance and depth of signal on the panel continue without instrumental measurement. [test HDR PQ Report](validation/formats/hdr-pq.txt)

```sh
target/release/playport --synthetic hdr-pq --seconds 12 --report hdr-pq.txt
```

The PQ configuration is verified in the compositor and the pixel test is done on a GPU target outside the screen.

### Synthetic HDR HLG pattern

The CPU test checked HLG codes at black, below and at the OETF transition, and at peak white. The Metal test compared neutral and colored RGB10A2 samples for direct HLG output and HLG-to-PQ conversion. Conversion uses the 1,000 cd/m² BT.2100 reference display and gamma 1.2. Seventeen tests passed, along with Clippy on Apple Silicon and Windows x64 MSVC and the macOS Intel build check. [ITU-R BT.2100 recommendation](https://www.itu.int/rec/R-REC-BT.2100)

In two synthetic 720p60 runs of about ten seconds on the M1 Mac with Metal, each path received 602 frames with zero invalid frames.

| Output | Submitted frames | Submitted FPS | p95 arrival → submission |
| --- | ---: | ---: | ---: |
| [BT.2100 HLG](validation/formats/hdr-hlg.txt) | 593 | 59.18 | <14.000 ms |
| [HLG converted to BT.2100 PQ](validation/formats/hlg-to-pq.txt) | 597 | 59.57 | <4.750 ms |

```sh
target/release/playport --synthetic hdr-hlg --seconds 10 --report hdr-hlg.txt
target/release/playport --synthetic hdr-hlg --hlg-to-pq --seconds 10 --report hlg-to-pq.txt
```

Direct HLG output requires surface support for BT.2100 HLG. The project's wgpu DX12 backend offers PQ signaling on RGB10A2.

### Experimental P010 HDR capture

`--capture-hdr pq` and `--capture-hdr hlg` require the source media type to specify limited-range P010, BT.2020 primaries, BT.2020 NCL, and the selected transfer. `--hlg-to-pq` also works with HLG capture. On macOS, format extensions must agree with the sample attachments. On Windows, color attributes come from the native and negotiated media types. [Media Foundation color matrix](https://learn.microsoft.com/windows/win32/api/mfobjects/ne-mfobjects-mfvideotransfermatrix)

Nineteen tests passed on the M1 Mac, including Core Media PQ and HLG descriptors and rejection of mismatched transfer or range. The `--capture-hdr pq` run rejected the NV12 FaceTime input before submitting frames. The eight-second SDR retest of the camera submitted 238 frames. The eight-second synthetic HLG-to-PQ retest submitted 478. Both retests had zero invalid frames. [Diagnostics for SDR input rejection](validation/formats/hdr-capture-sdr-rejected.txt)

Clippy passed on Apple Silicon and on the target Windows x64 MSVC, including the compilation of the test that builds Media Foundation types. The cross-check macOS Intel also passed. The execution on Windows, capture with HDMI capture card HDR, static mastering metadata and luminance measurement in the panel are still pending.

## Phase 5 · Local selection and profiles

At launch without arguments, the app offers a video input, an SDR mode, and optional audio devices. Profiles store stable device IDs and a mode key with geometry, rational FPS, layout, and metadata. The app saves the profile after the first video submission. A profile set to reopen at launch falls back to selection if its device or mode disappears. The app enumerates audio separately from video.

On the M1 Mac, the setup window selected FaceTime HD in NV12 at 720p30, opened preview, and saved a temporary profile. The first run submitted 471 frames. The next run restored the profile automatically and submitted 192 frames. Both had zero invalid frames and audio disabled. Twenty-one tests passed, including profile writes and replacement, restoration by exact device ID, and rejection of a saved 60 fps mode that changed to 59.94 fps. Clippy passed on Apple Silicon and Windows x64 MSVC, and the macOS Intel build check passed.

Windows device selection and physical reconnection await validation. The setup window offers SDR modes. Experimental HDR capture is available through the CLI.

### Volume & Mute

The toolbar and setup screen offer volume from 0 to 100% and a mute control. **M** toggles mute in preview. The PCM test verified gain changes, queue consumption while muted, ramped recovery, and gain preservation across generations. Profile tests covered the new controls and legacy profiles, which start at 100% and unmuted.

On the M1 Mac, a synthetic preview test changed volume from 35% to 60%, unmuted with **M**, and muted again with the **Mute** checkbox. The report confirmed three changes and 3,284 submitted video frames. Audio stayed in its opening state during this test. [Window report](validation/audio/volume-controls.txt)

A separate CLI test opened Core Audio with a 48 kHz input and 44.1 kHz virtual output, set volume to 35%, and muted playback. The monitor consumed 518,144 audio frames while muted, and the preview submitted 712 video frames. The ring had zero underruns or overflows and the backend reported one xrun. Twenty-three tests passed along with the Windows x64 MSVC and macOS Intel checks. [Core Audio report](validation/audio/volume-mute.txt)

### Signal state

Diagnostics monitor callbacks, valid frames, and repeated source timestamps before presentation. The upload paths also sample plane pixels. An unchanged signature can indicate a static scene. IOSurface checks activity and timestamps without reading pixels on the CPU. The preview goes black after two seconds without callbacks or valid frames. Warnings appear in the toolbar and window title.

The 17-second synthetic exercise on the M1 Mac detected an unchanged image at 4.020 s, signal loss at 9.038 s, and a repeated timestamp at 14.003 s. Video recovered after each event and submitted 833 frames. Muted Core Audio consumed 739,328 frames in one generation. The ring recorded zero underruns or overflows and the backend reported one xrun. [Signal exercise](validation/signal/exercise.txt)

FaceTime NV12 at 720p30 submitted 238 frames through upload and 239 through IOSurface. Both paths had zero invalid frames and signal observation p95 below 0.125 ms. Twenty-seven tests passed, along with Apple Silicon and Windows x64 MSVC Clippy and the macOS Intel build check. [FaceTime upload](validation/signal/facetime-upload.txt) · [FaceTime IOSurface](validation/signal/facetime-iosurface.txt)

### Switch devices during preview

Profile editing uses the same window. Capture continues while the selector is open, and presentation resumes when it closes. Applying a video change stops the previous capture worker before starting a new generation. An audio-only change leaves the video generation and its counters running. Configuration and error events from earlier generations are ignored.

On the M1 Mac, FaceTime HD switched from NV12 720p30 to 480p30 in the same window. The new generation submitted 226 valid frames and saved 480p in the profile. A separate test switched audio from Steam Streaming Speakers at 44.1 kHz to Microsoft Teams Audio at 48 kHz, preserving mute and the 35% volume setting. Video stayed in generation 1 and submitted 443 frames. The totals include the time that presentation was paused while the selector was open. [Video mode switch](validation/setup/switch-video.txt) · [Audio output switch](validation/setup/switch-audio.txt)

28 tests have passed. Clippy passed on Mac M1 and on Windows target x64 MSVC. Cross-check for macOS Intel has passed. The exchange between two physical capture cards still needs validation.

### Video input reconnection

When the backend reports a disconnected device during a profile preview, the app clears the image and tries to reopen the same device and mode every second. The first new video submission records recovery. Opening the selector pauses retries, and applying a different video route cancels them.

On the M1 Mac, `--synthetic reconnect --seconds 9` simulated a loss of the active video input. The first retry found it unavailable. The second restored NV12 720p60 and submitted 255 valid frames. Core Audio kept one session and consumed 350,208 frames while muted, with zero ring underruns or overflows and one backend xrun. [Reconnection report](validation/setup/reconnect-synthetic.txt)

The 28 tests passed. Clippy passed in Apple Silicon and on the target Windows x64 MSVC, and cross-checks passed on macOS Intel. The removal and reintegration of a capture card remain pending on both systems.

## Phase 6 · macOS package for local testing

In the initial macOS packaging test, `packaging/macos/package.sh` produced `target/dist/PlayPort-macos-universal.zip` with both architectures in one `PlayPort.app`. The extracted bundle passed ad hoc signature checks for both architectures and contained camera and microphone usage descriptions. Its dynamic dependencies were macOS libraries. Both slices and `Info.plist` specified macOS 14.0 as the minimum.

On the M1 Mac with macOS 26.6.2, LaunchServices opened the bundle extracted outside the project. Two five-second synthetic runs submitted 291 frames natively on arm64 and 293 on x86_64 through Rosetta, with zero invalid frames. Twenty-eight tests passed. [arm64 report](validation/distribution/macos-arm64.txt) · [x86_64 report](validation/distribution/macos-x86_64.txt)

Permission prompts in the packaged app and execution on an Intel Mac and macOS 14 are pending. Developer ID signing and notarization are also pending. [Distributing software on macOS](https://developer.apple.com/macos/distribution/)

## Phase 6 · Windows x64 package and CI

`packaging/windows/package.py` creates a portable ZIP with `PlayPort.exe`. The standard build uses MSVC. GitHub Actions builds both platforms, checks startup with `--help` on the extracted Windows executable, and uploads the ZIPs as artifacts. The workflow passed `actionlint` and ran successfully for v0.1.1. [GitHub Actions run](https://github.com/coelhomarcus/playport/actions/runs/47298942179)

An earlier cross-build on the M1 Mac used LLVM-MinGW 20261202 for `x86_64-pc-windows-gnullvm` and produced `target/dist/PlayPort-windows-x64-gnullvm.zip`. The extracted executable matched the compiled binary. Inspection confirmed an unsigned PE32+ AMD64 executable with Media Foundation, DXGI, and MMDevice imports and no dynamic MinGW runtime dependency. [LLVM-MinGW](https://github.com/mstorsjo/llvm-mingw/releases/tag/20261202)

Twenty-eight local tests passed on the M1 Mac, and Clippy passed for Windows x64 MSVC. Windows 11 validation with D3D12, WASAPI, and an HDMI capture card and public code signing are pending.

## Open criteria

Phase 1 still requires physical Windows testing with Media Foundation and D3D12, comparison with DirectShow and D3D11, HDMI capture on both platforms, and external measurement. IOSurface compatibility and cadence with HDMI capture cards also await testing. Audio prototype tests ran in parallel. [Compatibility and test protocol](compatibility.md)

Phase 3 requires at least 60-minute hardware sessions and A/V offset measurements against an optical and acoustic reference. The current test setup has a FaceTime camera, integrated audio, and virtual outputs. WASAPI, physical removal, and the HDMI path with embedded audio need appropriate test hardware.
