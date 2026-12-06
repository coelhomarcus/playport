# Design decisions from OBS and Veyra

The [OBS](obs.md) and [Veyra](veyra.md) reports identify the source revisions for these observations. The [compatibility and test protocol](../compatibility.md) defines how to validate the decisions.

| Mechanism | Decision | Required evidence |
| --- | --- | --- |
| Separate audio and video callbacks | Adopt separate startup, recovery, and stream generations as well. | Compare video frame counts and percentiles during audio switching, failure, and recovery. |
| Unbuffered latest-frame preview | Adapt it to a one-slot mailbox after decoding and a bounded buffer pool. | Under overload, replacement counts should increase and frame age should return to baseline afterward. |
| Format selection by processing cost | Require exact selection and report differences in negotiation. | Compare the requested, negotiated, and delivered format for each opening. |
| Decode by format | Permit drops of independent MJPEG images. Use dependency recovery for interframe codecs. | Inject overload and discontinuities and measure latency from the original packet. |
| Reduction in chroma or decode depth | Keep source chroma and precision in the fidelity profile. | Validate chroma patterns and precision steps for all advertised modes. |
| Native GPU import | Evaluate native import, such as DXGI shared buffers, against CPU-to-GPU upload. | Measure copies, driver retention, queue depth, and latency on each GPU. |
| Video queueing and pacing | Start without timestamp-based holding. Make any cadence smoothing an explicit option after comparison. | Measure cadence and optical latency on displays with matching and different refresh rates. |
| Event-driven WASAPI and recovery | Evaluate the Windows path and compare direct APIs with library backends on each platform. | Measure period, occupancy, underruns, and recovery. |
| Clock correction and A/V alignment | Estimate drift against the output clock and calibrate A/V offset separately. | Simulate ppm differences, jitter, and discontinuities, then run 60-minute sessions with physical devices. |
| Automatic alignment based on video timing | Keep it out of the critical video path. Allow an explicit audio delay. | Measure a synchronized flash and click and verify video cadence with audio disabled. |
| Integration with libobs, Veyra code, or vendor SDKs | Use them as implementation references. | Review licenses and demonstrate a compatibility benefit before incorporating a component. |
