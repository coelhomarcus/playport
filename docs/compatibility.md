# Compatibility and test protocol

## Initial matrix

| Platform | Proposed target | Available equipment | Validation status |
| --- | --- | --- | --- |
| macOS Apple Silicon | macOS 14 or later | macOS 26.6.2 (25G83), SDK 26.5, Apple M1 with Metal, 2560 × 1600 Retina LCD, FaceTime HD camera, and 48 kHz built-in audio | FaceTime NV12 at 720p30 and 480p30 using upload and IOSurface import. Core Audio with the built-in microphone, speakers, and a virtual output. HDMI capture, an external display, and external audio are pending. |
| macOS Intel | macOS 14 or later, candidate | x86_64 synthetic playback through Rosetta on an M1 Mac | Native Intel execution and performance are pending. |
| Windows x64 | Windows 11 with Media Foundation and D3D12 | Cross-checks for MSVC, a native build and CLI smoke test on GitHub Actions, and an LLVM-MinGW package inspected on Mac | D3D12 preview, WASAPI endpoints, HDMI capture, and DirectShow comparison are pending on a physical Windows machine. |

The December 3, 2026 inventory found no USB capture card on the Mac. The initial hardware matrix should include a UVC capture card offering both 59.94 and 60 fps, a card with a 4:2:2 mode, embedded audio, and an independent audio output. The proposed minimum OS versions depend on building and running on the target systems.

## Reproducible protocol

1. Record the card model, firmware, driver, connection and port, OS version, GPU, display, refresh rate, and version or commit of each application. Keep the source and scene consistent between runs.
2. Enumerate modes and select an exact index. Save the requested and negotiated modes, the first actual sample, and error counts. Test 59.94 and 60 fps separately. Run the capture continuously and test recovery from a temporary overload.
3. After a 30-second warm-up, run each combination three times for five minutes. Record received and submitted FPS, p50/p95/p99 per stage, drops, copies, in-flight buffers, and CPU, GPU, and memory trends. Record whether observation begins before or after decoding.
4. Compare the OBS projector with filters and recording disabled and log its buffering configuration. On Windows, also test Veyra with effects, frame generation, and enhancements disabled. Record any active pacing. Open one application at a time. On macOS, include the native Metal path when available.
5. For external latency, use a controlled flash and a high-speed camera or photodiode. Calibrate differences between displays and the delay of the direct splitter path. Collect at least 100 events per condition and record temporal resolution and instrument uncertainty. For audio and A/V, add a synchronized click and external acquisition or loopback.
6. Check chroma, range, and orientation with known patterns. Test HDMI signal loss, USB removal, device contention, display switching, and suspend/resume. Repeat with audio enabled, disabled, switched, and disconnected. Extend the matrix to sessions of at least 60 minutes.

Record results in the [validation log](validation.md). The diagnostics distinguish submission, GPU completion, and physical display.
