//! Tells the event loop when a video capture device is connected or removed,
//! so the home screen can list it without a manual refresh.

use std::ffi::c_void;

use anyhow::{Result, bail};
use windows::{
    Win32::Devices::DeviceAndDriverInstallation::{
        CM_NOTIFY_ACTION, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL,
        CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
        CM_NOTIFY_FILTER_0, CM_NOTIFY_FILTER_0_0, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
        CM_Register_Notification, CM_Unregister_Notification, CR_SUCCESS, HCMNOTIFICATION,
    },
    core::GUID,
};
use winit::event_loop::EventLoopProxy;

use crate::Event;

/// KSCATEGORY_VIDEO_CAMERA, the interface Media Foundation lists capture
/// devices from.
const VIDEO_CAMERA: GUID = GUID::from_u128(0xe5323777_f976_4f5b_9b55_b94699c46e44);

/// Sends `Event::DevicesChanged` until dropped.
pub struct Watch {
    handle: HCMNOTIFICATION,
    proxy: *mut EventLoopProxy<Event>,
}

impl Watch {
    pub fn new(proxy: EventLoopProxy<Event>) -> Result<Self> {
        let filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            u: CM_NOTIFY_FILTER_0 {
                DeviceInterface: CM_NOTIFY_FILTER_0_0 {
                    ClassGuid: VIDEO_CAMERA,
                },
            },
            ..Default::default()
        };
        let proxy = Box::into_raw(Box::new(proxy));
        let mut handle = HCMNOTIFICATION::default();
        // SAFETY: the proxy outlives the registration: Drop unregisters,
        // which waits for running callbacks, before freeing it.
        let result = unsafe {
            CM_Register_Notification(&filter, Some(proxy.cast()), Some(changed), &mut handle)
        };
        if result != CR_SUCCESS {
            drop(unsafe { Box::from_raw(proxy) });
            bail!("CM_Register_Notification failed ({})", result.0);
        }
        Ok(Self { handle, proxy })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            let _ = CM_Unregister_Notification(self.handle);
            drop(Box::from_raw(self.proxy));
        }
    }
}

unsafe extern "system" fn changed(
    _handle: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    _data: *const CM_NOTIFY_EVENT_DATA,
    _size: u32,
) -> u32 {
    if action == CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL
        || action == CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL
    {
        // SAFETY: the context is the proxy Watch keeps alive.
        let proxy = unsafe { &*context.cast::<EventLoopProxy<Event>>() };
        let _ = proxy.send_event(Event::DevicesChanged);
    }
    CR_SUCCESS.0
}
