use anyhow::{Context, Result, bail};
use block2::RcBlock;
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice};
use objc2_foundation::NSString;
use std::{sync::mpsc, time::Duration};

pub fn authorize(
    media: Option<&NSString>,
    label: &str,
    cancelled: impl Fn() -> bool,
) -> Result<bool> {
    // The block only forwards a boolean and may be invoked on an OS thread.
    unsafe {
        let media_type = media.context("AVFoundation media type is unavailable")?;
        match AVCaptureDevice::authorizationStatusForMediaType(media_type) {
            AVAuthorizationStatus::Authorized => Ok(true),
            AVAuthorizationStatus::NotDetermined => {
                let (send, receive) = mpsc::sync_channel(1);
                let completion = RcBlock::new(move |allowed: objc2::runtime::Bool| {
                    let _ = send.try_send(allowed.as_bool());
                });
                AVCaptureDevice::requestAccessForMediaType_completionHandler(
                    media_type,
                    &completion,
                );
                while !cancelled() {
                    match receive.recv_timeout(Duration::from_millis(100)) {
                        Ok(true) => return Ok(true),
                        Ok(false) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                            bail!("{label} permission denied")
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
                Ok(false)
            }
            _ => bail!("{label} access denied by macOS"),
        }
    }
}
