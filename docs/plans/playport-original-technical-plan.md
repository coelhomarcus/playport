# Technical plan — Rust capture player for Windows and macOS

Reference date: December 3, 2026. The product name had not yet been selected.

This plan is based on source code review and official documentation. The review included no runs with physical capture cards and produced no benchmark results. The proposed numbers are engineering targets for future validation.

## 1. Product goals and behavior

Build a Rust desktop app for selecting a capture card and audio input and output, then playing in a window or fullscreen. The app should remember the configuration and reconnect devices on subsequent launches.

Priorities

1. Preserve the information delivered by the capture card in modes explicitly supported by the app and display.
2. Minimize the latency added by the application and prevent it from growing during the session.
3. Keep video and audio processing, queues, scheduling, and recovery independent.
4. Make it easy to open the preview and play on Windows and macOS.

Default preview should keep showing video when audio is disabled, begins later, changes output, or loses an audio-only device. Removing shared hardware or encountering a driver restriction can affect both paths. Record that cause and recover the shared session while keeping software dependencies between the paths to a minimum.

### How to interpret “without delay”

The engineering target is **the lowest practical measured latency, with default video presentation independent of audio timing**. The full chain includes the source, capture card, transport, driver, any required decode, the app, the GPU, the compositor, and the display. The app controls part of that chain.

Measure these intervals separately.

- In-app latency from sample arrival through processing, GPU submission, and observable presentation.
- External video latency from source event to visible image.
- External audio latency from source sound event to audible output.
- A/V offset and its change over the session.

One frame period is about 16.67 ms at 60 fps and 8.33 ms at 120 fps. These values come from dividing one second by the frame rate. Measure total capture latency separately.

### How to interpret “total fidelity”

Preserve the received resolution, cadence, bit depth, color information, and audio channels. Perform display and audio output conversions correctly and explicitly. Fidelity can require YUV-to-RGB conversion, color management, and clock correction. Information lost at the source or capture card cannot be recovered.

Distinguish the **requested mode**, the **negotiated mode**, and the **data actually received**. Report changes to resolution, FPS, chroma subsampling, or bit depth.

## 2. Repositories analyzed and conclusions

Revisions inspected:

| Project | Observed branch | Commit |
|---|---|---|
| OBS Studio | master | `d6101e1a8a38447f10eddc434c30f347ea827452` |
| NRVideo Veyera | main | `fd534f435cb98718eec1d75dd9204628443c74b6` |
| libdshowcapture in the reviewed OBS revision | OBS submodule | `8878638324393815512f802640b0d5ce940161f1` |

The source links below pin these revisions. Record the SHAs again if reviewing later versions.

### 2.1 OBS separates audio and video

`win-dshow.cpp` uses separate audio and video callbacks and configurable buffering. `OBSAVCapture.m` uses separate queues for the two sample types on macOS. OBS's asynchronous source documentation describes audio synchronization through timestamps. A capture player also needs its own presentation and queue policies for interactive play. [O1], [O2], [O3]

On the unbuffered asynchronous path, `ready_async_frame` selects the latest frame. The graphics loop renders at its own cadence. Examine both when measuring the wait between arrival and display. [O4], [O5]

In Windows monitoring, `process_audio_delay` uses the previous video time and output padding. On macOS, the monitor uses three AudioQueue buffers, about 30 ms each, with about 90 ms of prefill for startup and recovery. These figures describe the buffering policy in the source code. Total OBS latency requires measurement. [O6], [O7]

The Windows hardware decode path can transfer its result back to CPU memory. Measure the copies on the actual path. [O8]

**Application to PlayPort.** Study OBS device compatibility and timestamps, then build and measure dedicated video presentation and audio playback paths. The initial architecture treats libobs as a reference.

### 2.2 Veyra provides a closer reference

The reviewed Windows app uses C++20, Qt/QML, and Direct3D 12. Its non-Windows CMake path builds a separate OBS module. The reviewed revision includes no macOS player. [V1]

`CaptureCardSource.cpp` uses DirectShow and replaces the pending frame when a new one arrives. Staging and consumption use additional buffers even though the logical queue has one slot. The optimized upload path copies from the driver into mapped upload memory, with a fallback when necessary. [V2], [V3]

`WasapiAudioInput` uses a dedicated worker and independent recovery. `CaptureAudioSession` queues and resamples audio and aligns it against presented video timing observations. The 1,500 ms automatic delay and 2,000 ms queue caps are defensive limits. Measure normal latency separately. [V4], [V5]

Cost-based format ranking affects fidelity. `planarToNv12` can reduce MJPEG 4:2:2 to 4:2:0, and the `convertToNv12` fallback can reduce depth to eight bits. A preservation profile should retain the received precision and chroma where supported. [V6], [V7]

Under jitter, `LiveCapturePacer` can hold a frame for up to 8 ms or half a frame period, whichever is smaller. Measure the cadence and latency tradeoff. [V8]

**Application to PlayPort.** Study negotiation, mailbox behavior, ownership, recovery, and metrics. Define the project's own fidelity, queueing, and presentation policies.

## 3. Required implementation research

Complete this source review as part of the implementation work.

### Procedure

1. Check out both reference repositories and their directly relevant dependencies.
2. Pin the revisions and record the SHA, version, platform, and build configuration.
3. Follow the files and symbols below from capture through processing and output.
4. Map the data paths and record every queue, buffer, copy, conversion, thread, and clock source.
5. Distinguish source observations, hypotheses, and measured results.
6. Propose decisions for PlayPort with a rationale and validation test for each.
7. Proceed to proofs of concept once the decisions are documented.

### Minimum reading list

| Project and file | Symbols or topic |
|---|---|
| OBS: `plugins/win-dshow/win-dshow.cpp` | `OnVideoData`, `OnAudioData`, `SetupBuffering`, video/audio negotiation |
| OBS: `deps/libdshowcapture/src/source/capture-filter.cpp` and `device.cpp` | `CapturePin::Receive`, timestamps, allocator, buffering suggestions |
| OBS: `plugins/win-dshow/ffmpeg-decode.c` | Decode and transfers between GPU and CPU |
| OBS: `libobs/obs-source.c` | `cache_video`, `ready_async_frame`, `obs_source_update_async_video`, timing adjustment |
| OBS: `libobs/obs-video.c` | `obs_graphics_thread_loop`, cadence and presentation |
| OBS: `plugins/win-wasapi/win-wasapi.cpp` | `ProcessCaptureData`, clocks, events and reconnection |
| OBS: `libobs/audio-monitoring/win32/wasapi-output.c` | `process_audio_delay`, padding, output startup |
| OBS: `plugins/mac-avcapture/OBSAVCapture.m` and `plugin-main.m` | Queues, CMSampleBuffer, CVPixelBuffer, IOSurface and fast path |
| OBS: `libobs/audio-monitoring/osx/coreaudio-output.c` | AudioQueue, buffers and prefill |
| Veyra: `src/source/CaptureCardSource.cpp` | `SampleCB`, configuration, mailbox, drop, `tryRead` |
| Veyra: `src/source/WasapiAudioInput.cpp` | Capture, events, timestamps, and recovery |
| Veyra: `src/sink/CaptureAudioSession.cpp` and `WasapiAudioSink.cpp` | PCM queue, clock, resampling, offset, and output |
| Veyra: `include/veyra/sink/CaptureSyncTarget.h` | Estimate of synchronisation and measurement limits |
| Veyra: `include/veyra/pipeline/CaptureUploadFrame.h` | Copies, uploads, fences and lifetime |
| Veyra: `CaptureFormatRank.h`, `CaptureFormatSelection.h`, `CaptureMediaType.h` in `include/veyra/source` | Negotiation and color metadata |
| Veyra: `src/source/CaptureCompressedDecoder.cpp` | Chroma preservation and depth in the decode |
| Veyra: `include/veyra/engine/LivePresentationTiming.h`, `src/engine/VideoPresenter.cpp`, `src/gfx/PresentSink.cpp` | Pacing, VSync, presentation, and output color mode |

### Research deliverables

- `docs/research/obs.md`: implementation map and referenced findings.
- `docs/research/veyra.md`: same format, including quality commitments.
- `docs/research/comparison.md`: decision to adopt, adapt or exclude each mechanism.
- `docs/architecture/decisions.md`: candidate backends, criteria and choices after prototypes.
- `docs/compatibility.md`: hardware available, minimal versions proposed and real coverage.

For each finding, record the repository, SHA, file, symbol, observed behavior, consequence, and pending validation. Review component licenses before incorporating code or dependencies. OBS declares GPLv2 or later, and Veyra declares GPLv3. Individual files and dependencies may have separate terms. [L1], [L2]

## 4. Recommended architecture

### Independent pipelines with shared timing observations

```mermaid
flowchart TB
    V["Video input"] --> VC["Capture and decode when required"]
    VC --> M["Latest frame"]
    M --> R["Color conversion and GPU"]
    R --> T["Display"]
    A["Audio input"] --> AC["PCM capture"]
    AC --> B["Bounded buffer"]
    B --> C["Gradual clock correction"]
    C --> S["Audio output"]
    O["Clocks, timestamps, and metrics"] -.-> M
    O -.-> C
```

Audio and video should be independent in processing and scheduling. One device can supply both through a native session with separate callbacks. Use a single hardware session when the device API requires it.

### 4.1 Video

- Capture in explicitly negotiated format and validate the samples received.
- Keep the callback short. Timestamp, retain or copy if needed, publish, and return.
- Allow at most one complete ready-to-use frame in the mailbox.
- Replace the old pending frame on arrival and release its resources safely.
- Select the newest frame near the actual rendering opportunity.
- Bound in-flight work and the presentation backlog as well as the application queue.
- Reuse buffers and textures. Count CPU copies, uploads, and GPU-to-CPU transfers.
- Present video independently of audio startup, buffering, errors, and recovery.

Place the main mailbox after decoding so it contains complete frames. H.264 and HEVC packets may depend on earlier packets. Their compressed queues need explicit bounds, a drop policy, and keyframe recovery. Evaluate independent-image drops separately for MJPEG.

A one-frame logical queue can use multiple physical buffers. Capture, decode, and the GPU can use resources concurrently. Use a bounded pool, explicit ownership, and release after GPU completion. Holding too many driver samples can stall capture.

### 4.2 Audio

- Choose input and output independently, using persistent identifiers.
- Use dedicated capture and playback events or callbacks.
- Use pre-allocated ring buffer, with capacity and occupancy measured in audio frames and milliseconds.
- Use the output clock as the consumption reference.
- Estimate drift between input and output rates and correct it with adaptive resampling when needed.
- Avoid allocation, disk I/O, synchronous logs, prolonged locks and interface work on audio callback.
- Output controlled silence and recover from underruns. Use an explicit policy to catch up after overflow.
- Reset estimators and queues when there is discontinuity or device exchange.

**Jitter** is variation in arrival timing. **Drift** is a persistent rate difference between clocks. **A/V offset** is the timing difference between presented sound and video. Estimate drift from timestamps and a filtered trend, and bound the speed and magnitude of correction.

Continuous bit-perfect playback and drift correction have different requirements across independent devices. Offer a bypass when the conditions are met, and report rate conversion, channel mapping, gain, and timing correction.

### 4.3 A/V synchronization

Record device timestamps separately from monotonic arrival times. Map both streams to a common clock before comparing them.

In the default game mode:

- Present video at the next rendering opportunity.
- Use the smallest stable audio buffer and correct drift when needed.
- Delay audio explicitly if it arrives ahead of video.
- Reduce audio pipeline latency first when audio lags. A negative offset cannot provide samples before capture.

Strict A/V alignment that delays video can be an optional mode with a stated latency cost. Keep it disabled in the lowest-latency profile. Start video independently of audio calibration.

### 4.4 Control, threads, and lifetime

Keep device selection, configuration, UI, and reconnection on the control path. Run potentially blocking device calls on dedicated workers and schedule real-time callbacks through their native APIs.

Each pipeline has a generation. Audio-only switches or reconnects invalidate audio callbacks and resources only. Resetting a shared native session renews both generations. Ignore stale callbacks and release old buffers once the consumer and GPU are finished. Maintain independent recovery states.

## 5. Implementation stack and backends

### General recommendation

Use Rust for the shared core and native capture and audio APIs. Choose the renderer after testing integration with the final window. Use D3D11/DXGI on Windows and Metal on macOS as interoperability references. Evaluate wgpu for shared rendering against format, transfer, color, and presentation requirements.

| Area | Windows | macOS |
|---|---|---|
| Initial capture | Media Foundation, Asynchronous Source Reader | AVFoundation, VideoDataOutput |
| Compatibility | Compare DirectShow on target devices | List formats and APIs effectively available |
| Reference rendering | D3D11/DXGI | Metal/CoreVideo |
| Audio | Event Oriented WASAPI | Core Audio/HAL/Audio Unit |
| Bindings Rust | `windows` family | `objc2` family and Core Audio/CoreVideo bindings |
| Candidate Interface | `winit` and light UI, like `egui` | Same layer when integration meets the criteria |

Fix versions and test their implementations. Minimum system and architecture versions enter the compatibility matrix; support for a platform does not automatically prove support for all of its architectures.

### 5.1 Windows

The asynchronous Source Reader returns samples through `OnReadSample`. The synchronous call can block. Evaluate `MF_LOW_LATENCY`, avoid unnecessary transforms, and verify the negotiated result. Compare Media Foundation and DirectShow by device, format, fidelity, and latency. [P1], [P2]

`MF_SOURCE_READER_D3D_MANAGER` lets compatible decoders use D3D buffers. Confirm the actual sample type, copies, and synchronization on each card. [P3]

Start with event-driven shared WASAPI and query supported periods through `IAudioClient3` where available. Test the shortest stable period accepted by each device and driver. Include exclusive mode as a comparison. [P4], [P5]

Query presentation capabilities and limit work in flight. Measure VSync and lower-latency modes along with their visual effects. The default should balance an intact image with low latency. Expose tearing as an advanced option if supported.

### 5.2 macOS

Use AVFoundation with a dedicated video queue and `alwaysDiscardsLateVideoFrames = true`. Apple describes this as a bound on the final queue that helps prevent late frames from accumulating. Size processing capacity and count drops. [P6]

Choose an output format supported by the active device and mode. Avoid requesting BGRA when it forces an unnecessary conversion. Preserve color attachments and CMSampleBuffer timestamps. [P7]

Evaluate `CVMetalTextureCache` for importing CVPixelBuffer planes as Metal textures. Retain resources until GPU commands complete and make ownership explicit in the Rust wrappers. [P8]

Implement input and output through Core Audio/HAL or use a library that exposes the required controls and timestamps. Include camera and microphone permissions, output switching, suspend, and reconnect.

### 5.3 Libraries and interface

Evaluate the pinned `cpal` version against direct WASAPI and Core Audio. Confirm actual buffer sizes, timestamps, recovery, and supported configuration. [P11]

Native resource import through `wgpu` depends on backend-specific interoperability, ownership, and safety rules. Test D3D11 resource sharing with a DX12 renderer. Available surface formats, color spaces, and present modes depend on capabilities. `desired_maximum_frame_latency` is a backend hint. [P9], [P10]

Render **video and controls in the target window** and measure any added compositing, copies, or waits. Choose the `winit`/`egui`/renderer combination after this test. Use native presenters with a shared core if the shared renderer exceeds the latency budget. Keep frame transport outside UI state and serialization.

## 6. Fidelity requirements

### Video

Register and preserve:

- Resolution and rational FPS, including the distinction between 60 and 60000/1001.
- Received format, including supported NV12, YUY2/UYVY, RGB/BGRA, and P010.
- Bit depth and chroma subsampling.
- Limited or full range, matrix, primaries, transfer function, and chroma siting.
- Strides, plane layout, orientation, aspect ratio, and progressive or interlaced scan.

Automatic selection should account for actual quality and capability as well as processing cost. Expose meaningful tradeoffs in the advanced profile. Verify the effective format when capture opens and after changes.

Use shaders with validated color conversion. Preserve 10-bit samples and 4:2:2 chroma through intermediate stages where supported. Offer 1:1 physical-pixel preview and aspect-preserving fit. Document the scaling method. Keep artistic filters, artificial sharpening, super-resolution, and frame generation out of the default path.

Label missing metadata as inferred or unknown in diagnostics and allow a per-device override.

### SDR, 10 bits and HDR

Start with SDR while carrying bit depth and metadata through the architecture. HDR requires its own transfer and color metadata in addition to the P010 layout.

Before advertising 10-bit or HDR, validate capture, decode, processing, texture precision, transfer function, surface color space, and display capabilities. HDR presentation on an SDR display requires an explicit conversion. Label unsupported modes or the available conversion.

### Audio

Preserve channels and sample rate where practical. Negotiate output and report every conversion. Use actual device rates. Provide volume, mute, and ramps to avoid pops. Leave AGC, denoising, EQ, and effects disabled by default.

Drops under overload keep the preview current but reduce motion fidelity. Avoid sustained losses in supported modes and report capacity limits before changing resolution or frame rate.

## 7. Suggested code organization

Start with modules and split into crates when there is a clear boundary. Let the prototypes guide abstractions.

| Module | Responsibility |
|---|---|
| `core` | Session, generation, events, capabilities and configuration |
| `media-types` | VideoFrame, AudioPacket, timebases, metadata and buffer ownership |
| `capture-windows` / `capture-macos` | Enumeration, negotiation, callbacks and reconnection |
| `audio-windows` / `audio-macos` | Input, output, clocks and native events |
| `video-presenter` | Mailbox, import/upload, conversion and presentation |
| `audio-engine` | Ring buffer, drift, resampling and recovery policy |
| `app` | Selecting devices, fullscreen, profiles and controls |
| `diagnostics` | Metrics, trace and local export of reports |

`VideoFrame` should hold sequence, generation, source timestamp with domain and timebase, monotonic arrival, geometry, color, and a CPU or GPU handle. `AudioPacket` should hold sample position, timestamps, format and channels, discontinuities, and generation. Preserve native ownership and thread restrictions without requiring every frame to become a `Vec<u8>`.

## 8. Phases and completion criteria

### Phase 0 — Research, hardware, and decisions

Write the Section 3 reports and identify available capture cards and audio outputs, OS versions, GPUs, displays, and capture modes. Define the initial support matrix and benchmark method.

**Completed when:** the paths of the projects are mapped, the candidate backends and their risks are documented and the tests required are reproducible.

### Phase 1 — Basic video on both platforms

Build a diagnostic executable for each platform. Enumerate devices and modes, open capture, validate format, show video with audio off, and report timestamps, copies, queues, and drops. Test the controls in the final window. Compare the relevant Windows paths and Metal interoperability on macOS.

**Complete when** Windows and macOS show stable video in a confirmed mode and report latency by stage. Record simulated coverage and hardware tests still needed if hardware is unavailable.

### Phase 2 — Independent audio

Add input and output selection, a ring buffer, native callbacks, and independent recovery. Test video with audio active, inactive, disconnected, and reconfigured.

**Complete when** audio operations leave video running, p50/p95/p99 comparisons have no unexplained regressions, and diagnostics expose the effective buffers and occupancy.

### Phase 3 — Clocks and stability

Implement timestamp mapping, filtered drift estimate, adaptive resampling, discontinuity detection and offset calibration. Run session of at least 60 minutes on the initial matrix.

**Complete when** queues, memory, and A/V offset remain stable during sustained capture and the reports account for underruns, overflows, and recoveries.

### Phase 4 — Fidelity and formats

Validate SDR, raw formats, MJPEG, and any other formats required by target capture cards. Test color accuracy and bit depth. Validate the complete path before advertising 10-bit or HDR.

**Complete when** all advertised modes preserve the stated characteristics and pass the specified visual and numerical patterns, with clear behavior for unsupported modes.

### Phase 5 — Setup and play

Add profiles, device selection, automatic reopening, fullscreen, aspect controls, 1:1 scaling, volume and mute, shortcuts, and status. Start video as soon as possible, independently of audio. Detect signal loss and frozen images.

**Complete when** a user can configure once and play on later launches, including after unplugging and reconnecting devices.

### Phase 6 — Distribution and validation

Provide reproducible builds, CI for the target platforms, physical-machine tests, Windows and macOS packages, and the permissions, signing, and notarization required for distribution. Export diagnostics locally. Playback should work without a network connection or account.

**Completed when:** installation and use work outside the development machines and the published matrix corresponds to the actual hardware tested.

Windows and macOS tests should start in parallel. Only estimate delivery time after knowing the plate matrix and the result of Phase 1.

## 9. Metrics and comparison protocol

### Mandatory instrumentation

| Metric | What It Proves |
|---|---|
| Received, decoded, submitted, and visibly presented FPS when observable | Locate losses and distinguish submission from display |
| Age of frame since arrival in app | Reveals internal accumulation without claiming age from sensor/source |
| Duration of callback, decode, conversion, upload and GPU | Locate processing cost |
| Pending and in-flight frames | Backlog in CPU/GPU/presentation |
| Ring occupancy and native buffers | Distinguish capacity, working reserve, and latency |
| Underruns, overflows, drops and discontinuities | Explains failures and recovery policies |
| Rate correction and estimate of drift | Display stability between clocks |
| A/V offset and how it was estimated | Distinguish software estimates from physical synchronization |
| CPU, GPU, and memory over time | Checks load support and leaks |

Export p50, p95, and p99 by stage. A return from `present()` records an API call. Use frame age, GPU queue depth, presentation events, and external measurements as available. If the platform supplies predecoded frames to callbacks, record this boundary and account for earlier decoding in the external comparison.

### Proposed initial targets

- Maximum one complete frame ready pending, in addition to limited processing/use resources.
- No queue without capacity limit and policy of drop/recovery.
- No video lock caused by exclusive startup, capture, output or audio reconnection operations.
- Under sustained load in a supported mode, prevent progressive latency growth and avoidable losses.
- Target p95 from original sample arrival through GPU submission below one source period, including decoding when performed by the app. Pair this metric with display and external measurements.
- Start with a small audio reserve based on actual device periods. Find the lowest stable value and document the tradeoff per device.
- Report changes to resolution, FPS, depth, chroma, range, or channels.

Establish external latency and A/V offset targets after benchmarking each card, mode, machine, display, and audio output. Claims about comparison with OBS require these measurements.

### Fair comparison

On Windows, compare PlayPort, OBS, and Veyra. On macOS, compare PlayPort, OBS, and the native prototype.

Use the same source, capture card, port, effective mode, display, refresh, and audio output. Run separate sessions for apps that compete for the device. Configure the OBS preview or projector with filters and recording disabled and document buffering. Disable effects, frame generation, and enhancements in Veyra and record any remaining pacing.

Measure external video delay using a controlled visual event and a high-speed camera or photodiode. Calibrate the direct splitter path and display delay. Use a known impulse and external acquisition or loopback for audio. Use a synchronized flash and click for A/V. Report temporal resolution, conditions, and instrument uncertainty.

### Test cases with real risk

- 59.94/60 fps and higher rates when offered; monitor with a different refresh rate.
- Raw and compressed formats, sizes/strides and different planes.
- Black/white band patterns, gradients, fine chroma, matrix and order of channels.
- Comparison of GPU conversion with numerical reference and documented tolerance.
- Clocks simulated with small differences in rate, jitter and discontinuities.
- USB removal/reconnection; HDMI loss/return; resolution change; busy device.
- Exchange/disconnection of audio output during play; denied and granted permissions.
- Suspend and resume, switching displays and fullscreen, and GPU device loss.
- Temporary CPU or GPU overload and recovery without replaying the backlog.

Automated tests should validate these contracts and catch regressions. Use physical capture cards, displays, and audio equipment for external measurements.

## 10. First usable delivery scope

Include video selection, optional audio input and output, explicit supported formats, windowed and fullscreen preview, aspect preservation, volume and mute, persistent profiles, reconnection, local diagnostics, and validated SDR. Add modes as the matrix is completed.

The first version focuses on capture and playback without requiring login or network access. Recording, streaming, scenes, plugins, AI, super-resolution, and interpolation are outside this milestone.

The first measurable milestone is **faithful, low-latency video on Windows and macOS with audio that leaves the video pipeline independent**. Validate these properties before polishing the interface.

## 11. Instruction ready to deliver to the agent

> Build a Rust desktop app for Windows and macOS that lets the user play through a capture card preview with selectable audio input and output. Use this technical plan.
>
> Review https://github.com/obsproject/obs-studio and https://github.com/Likely7/Veyra-NRVideo before choosing the architecture. Record commits and dependencies. Read the capture callbacks, queues, buffers, clocks, decoding, color conversion, rendering, presentation, and audio monitoring. Produce the reports in Section 3 with source and symbol links.
>
> Build independent audio and video pipelines. In the default mode, present video without waiting for audio. Keep one complete frame pending, use a bounded pool with clear ownership, and handle compressed codec dependencies separately. Use dedicated audio callbacks, bounded buffering, and drift control. Distinguish jitter, drift, and A/V offset.
>
> Preserve the data received in advertised modes. Compare what was requested, negotiated, and delivered. Report changes to resolution, FPS, chroma, and depth. Identify unknown metadata and validate SDR and 10-bit/HDR before advertising them.
>
> Demonstrate capture and presentation on both platforms before finishing the UI. Compare backends with hardware and measure video plus controls in the final window. Test the benefits of wgpu, CPAL, zero-copy, hardware decode, and exclusive mode before relying on them.
>
> Instrument queues, copies, timestamps, presentation, audio, and p50/p95/p99. Measure internal stages separately from external optical and acoustic latency. Compare OBS and Veyra with equivalent settings. Test drift, overload, and reconnect. Assign independent generations and record shared driver or hardware resets.
>
> Deliver source code, reproducible builds, decision reports, a compatibility matrix, and verifiable results. Check each phase against its criteria. State what was measured, simulated, or still depends on hardware. Treat “no delay” as a measured target for the lowest practical latency.

## Primary references

[O1]: https://github.com/obsproject/obs-studio/blob/d6101e1a8a38447f10eddc434c30f347ea827452/plugins/win-dshow/win-dshow.cpp
[O2]: https://github.com/obsproject/obs-studio/blob/d6101e1a8a38447f10eddc434c30f347ea827452/plugins/mac-avcapture/OBSAVCapture.m
[O3]: https://docs.obsproject.com/reference-sources
[O4]: https://github.com/obsproject/obs-studio/blob/d6101e1a8a38447f10eddc434c30f347ea827452/libobs/obs-source.c
[O5]: https://github.com/obsproject/obs-studio/blob/d6101e1a8a38447f10eddc434c30f347ea827452/libobs/obs-video.c
[O6]: https://github.com/obsproject/obs-studio/blob/d6101e1a8a38447f10eddc434c30f347ea827452/libobs/audio-monitoring/win32/wasapi-output.c
[O7]: https://github.com/obsproject/obs-studio/blob/d6101e1a8a38447f10eddc434c30f347ea827452/libobs/audio-monitoring/osx/coreaudio-output.c
[O8]: https://github.com/obsproject/obs-studio/blob/d6101e1a8a38447f10eddc434c30f347ea827452/plugins/win-dshow/ffmpeg-decode.c
[V1]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/CMakeLists.txt
[V2]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/src/source/CaptureCardSource.cpp
[V3]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/include/veyra/pipeline/CaptureUploadFrame.h
[V4]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/src/source/WasapiAudioInput.cpp
[V5]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/src/sink/CaptureAudioSession.cpp
[V6]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/include/veyra/source/CaptureFormatRank.h
[V7]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/src/source/CaptureCompressedDecoder.cpp
[V8]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/include/veyra/engine/LivePresentationTiming.h
[P1]: https://learn.microsoft.com/en-us/windows/win32/medfound/using-the-source-reader-in-asynchronous-mode
[P2]: https://learn.microsoft.com/en-us/windows/win32/medfound/mf-low-latency
[P3]: https://learn.microsoft.com/en-us/windows/win32/medfound/mf-source-reader-d3d-manager
[P4]: https://learn.microsoft.com/en-us/windows-hardware/drivers/audio/low-latency-audio
[P5]: https://learn.microsoft.com/en-us/windows/desktop/coreaudio/exclusive-mode-streams
[P6]: https://developer.apple.com/library/archive/technotes/tn2445/_index.html
[P7]: https://developer.apple.com/documentation/technotes/tn3121-selecting-a-pixel-format-for-an-avcapturevideodataoutput
[P8]: https://developer.apple.com/documentation/corevideo/cvmetaltexturecachecreatetexturefromimage(_:_:_:_:_:_:_:_:_:)
[P9]: https://docs.rs/wgpu/30.0.2/wgpu/struct.Device.html#method.create_texture_from_hal
[P10]: https://docs.rs/wgpu/30.0.2/wgpu/type.SurfaceConfiguration.html
[P11]: https://github.com/RustAudio/cpal
[L1]: https://github.com/obsproject/obs-studio/blob/d6101e1a8a38447f10eddc434c30f347ea827452/README.rst
[L2]: https://github.com/Likely7/Veyra-NRVideo/blob/fd534f435cb98718eec1d75dd9204628443c74b6/LICENSE

