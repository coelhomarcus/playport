# Compatibility and test protocol

## Initial matrix

| Platform | Proposed target | Available equipment | Validation status |
| --- | --- | --- | --- |
| Windows x64 | Windows 11 with Media Foundation and D3D12 | A native MSVC build, the tests on the WARP adapter, and a smoke test of the packaged executable on GitHub Actions | D3D12 preview on a physical GPU, WASAPI endpoints, HDMI capture, and the DirectShow comparison are pending on a physical Windows machine. |

Still to validate on Windows hardware: device selection and physical reconnection, native 480i and 576i modes that deliver both fields woven in one sample, switching between two capture cards, MJPEG and P010 capture, HDR capture with static mastering metadata and panel luminance, and acoustic and end-to-end latency. The initial hardware matrix should include a UVC capture card offering both 59.94 and 60 fps, a card with a 4:2:2 mode, embedded audio, and an independent audio output. The proposed minimum OS versions depend on building and running on the target systems.

## Reproducible protocol

1. Record the card model, firmware, driver, connection and port, OS version, GPU, display, refresh rate, and version or commit of each application. Keep the source and scene consistent between runs.
2. Enumerate modes and select an exact index. Save the requested and negotiated modes, the first actual sample, and error counts. Test 59.94 and 60 fps separately. Run the capture continuously and test recovery from a temporary overload.
3. After a 30-second warm-up, run each combination three times for five minutes. Record received and submitted FPS, p50/p95/p99 per stage, drops, copies, in-flight buffers, and CPU, GPU, and memory trends. Record whether observation begins before or after decoding.
4. Compare the OBS projector with filters and recording disabled and log its buffering configuration. On Windows, also test Veyra with effects, frame generation, and enhancements disabled. Record any active pacing. Open one application at a time.
5. For external latency, use a controlled flash and a high-speed camera or photodiode. Calibrate differences between displays and the delay of the direct splitter path. Collect at least 100 events per condition and record temporal resolution and instrument uncertainty. For audio and A/V, add a synchronized click and external acquisition or loopback.
6. Check chroma, range, and orientation with known patterns. Test HDMI signal loss, USB removal, device contention, display switching, and suspend/resume. Repeat with audio enabled, disabled, switched, and disconnected. Extend the matrix to sessions of at least 60 minutes.

Record results with the reports PlayPort writes. The diagnostics distinguish submission, GPU completion, and physical display.
