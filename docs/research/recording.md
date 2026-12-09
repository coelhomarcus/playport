# Instant replay and recording: design note

PlayPort can keep the last 30 or 60 seconds of the game and save them on a shortcut. It can also record with start and stop. This note compares how OBS Studio does both with the options open to PlayPort. It records the choices made before building.

OBS Studio was read at commit `d6101e1a8a38447f10eddc434c30f347ea827452` (December 3, 2026). OBS is GPL-2.0-or-later. PlayPort learns from its design only and copies no code.

## What OBS does

| Area | OBS Studio | Where |
| --- | --- | --- |
| Replay storage | A deque of encoded, reference-counted packets for both audio and video. Two limits bound it: time (`max_time_sec`, 15 s by default) and size (`max_size_mb`, 500 MB). | `plugins/obs-ffmpeg/obs-ffmpeg-mux.c`: `replay_buffer_data`, `replay_buffer_purge` |
| Purging | Nothing is purged until more than two video keyframes are held. Then packets leave the front while the buffer exceeds either limit, and the front keeps popping until it is a video keyframe. The buffer therefore always starts on a keyframe, and audio before it goes too. | `replay_buffer_purge`, `purge`, `purge_front` |
| Saving | The save request only marks a time. The next packet past it copies the whole buffer, references only, into a second array. Timestamps are rebased per track, and a thread pipes the packets to a separate muxer process (`obs-ffmpeg-mux`), which writes the file. Encoding never waits for the disk. | `save_replay_proc`, `replay_buffer_save`, `replay_buffer_mux_thread` |
| Interleaving and A/V start | Video is dropped until a keyframe. Audio that starts more than about a frame before the first video is pruned. Each track is then rebased so both start at zero, and packets go out in DTS order. | `libobs/obs-output.c`: `interleave_packets`, `prune_interleaved_packets`, `apply_interleaved_packet_offset` |
| Clock | Audio and video share one nanosecond clock. Audio is mixed in fixed 1,024-frame ticks at the output rate, with source audio buffered and timestamp-smoothed against that clock. | `libobs/media-io/audio-io.c`, `libobs/obs-audio.c` |
| Hardware encoders | Each vendor gets its own SDK plugin: `obs-nvenc` (NVENC), `obs-ffmpeg/texture-amf.cpp` (AMF), and `obs-qsv11` (Quick Sync). These plugins take the GPU-rendered NV12 texture directly when they can. The old Media Foundation encoder plugin (`win-mf`) is gone. | `plugins/` |
| MP4 | A native muxer, `plugins/obs-outputs/mp4-mux.c`, writes `avcC`, `hvcC` and `esds` from the encoder's extradata. It can write fragments as it goes and a full `moov` at the end. | `mp4_write_avcC`, `mp4_write_esds` |

## Options for PlayPort

| Question | Options | Choice |
| --- | --- | --- |
| What to encode | (a) Captured frames, as they leave the capture callback. (b) The filtered output, read back from the GPU after drawing. | **(a) Captured frames.** These are the game at the source's size and rate, without the window's scaling, the CRT, LCD or LUT filters, the pause menu or toasts. Option (b) would add a copy and a readback to the presentation path, sized to the window rather than the game, and it would stall when the window is hidden. |
| Where to tap | Copy inside the capture callback before or after the preview's copy. | **After.** The preview frame is copied and posted to the mailbox first. Then the same source planes are copied into a separate recording pool. The preview sees no extra delay, and the recorder never holds the preview's three pooled buffers. MJPEG passes its compressed bytes (about 100 KB) and is decoded on the encoder thread. When the recording queue is full, the frame is dropped for the recording and counted. The preview never waits. |
| Encoder | (a) Vendor SDKs (NVENC, AMF, QSV), like OBS. (b) Media Foundation encoder MFTs. (c) FFmpeg. | **(b) Media Foundation.** Every GPU vendor installs a hardware H.264 MFT (NVENC, AMF or Quick Sync behind the same interface), and Windows ships a software MFT as a fallback. They are reachable through the `windows` crate already in use, with no new dependency or license to review. The vendor SDKs would be three integrations, and FFmpeg would bring LGPL/GPL build questions. Hardware MFTs are asynchronous (event-driven) and the software one is synchronous, so a small driver handles both. H.264 High with no B-frames, a one-second GOP and CBR-like average bitrate. HEVC is a later step; H.264 plays everywhere. |
| Audio encoder | Media Foundation AAC MFT, or uncompressed PCM. | **AAC-LC at 48 kHz stereo** through the Windows AAC MFT. PCM in MP4 is not widely playable. |
| Muxing | (a) The Media Foundation sink writer. (b) A small MP4 writer of our own. | **(b) A small MP4 writer.** The replay buffer already holds encoded packets, and passthrough muxing through the sink writer needs codec extradata in a form each encoder reports differently. A writer of about 400 lines (`ftyp`, one `mdat`, a `moov` with `avc1`/`avcC` and `mp4a`/`esds`, 64-bit chunk offsets and edit lists for the start offset) is fully testable. The same writer streams recordings to disk and writes saved replays. |
| Replay buffer | A ring of raw frames, of encoded packets in memory, or of encoded segments on disk. | **Encoded packets in memory, like OBS.** Raw 1080p60 would take about 11 GB a minute. Packets at 20 Mbit/s take about 150 MB a minute. The ring is bounded by time (the chosen length plus one GOP) and by bytes, a hard cap of twice the expected size. It always starts on a video keyframe. |
| Cut on save | Save everything held, or cut at the first keyframe within the requested length. | **Cut.** The clip starts at the first video keyframe at most 30 or 60 s before the newest frame. Audio starts at the first packet at or after that keyframe. An edit list delays it by the remainder, under one AAC frame. Packets are reference-counted (`Arc<[u8]>`), so the snapshot is cheap, and a separate thread writes the file. |
| A/V clock | Device timestamps, or one monotonic clock. | **The monotonic clock (`Instant`, QPC).** A video frame's time is its arrival, rounded to the output frame grid (frames that fall on a taken slot are dropped, which also gives 30 fps from 60). Audio is mixed on a QPC-paced tick, 1,024 frames at 48 kHz. Each source (game audio from the monitor's input callback, and the microphone from its own WASAPI stream) is resampled to 48 kHz and drained through a small jitter buffer. A source that runs fast or slow against QPC is trimmed or padded at the buffer's edges, so sync holds over long recordings. The jitter buffer's depth is subtracted from audio times. |
| Format changes | Keep going, or end the file. | A new capture mode restarts the encoder. A recording in progress ends and is saved, and the replay buffer starts over. |
| HDR input | Tone-map, encode 10-bit HEVC, or decline. | **Decline for now.** Recording and replay report that HDR input is not supported. P010 SDR is reduced to 8 bits. |

## Bounds

- The video queue between the capture callback and the encoder holds 4 frames. Its buffers come from a pool that never grows past that.
- Audio rings hold 1 s per source. The mixer keeps 60 ms of jitter buffer and trims anything beyond 200 ms.
- The replay ring is bounded by time and by bytes, as above.
- A recording keeps only its sample tables in memory, about 20 bytes per frame (about 4 MB an hour at 60 fps).

## Not covered

- Shortcuts while another app has the focus are opt-in (**Work in the background**), through `RegisterHotKey`, and keys Windows keeps for itself, such as F12, stay with the window.
- Since recordings are written as fragmented MP4 and finished into a plain one, a crash leaves a file that plays up to the last fragment. Replays are kept in memory, so a crash loses the replay kept so far.
