//! Keeps the display awake during a preview. Someone playing with only a
//! controller sends no keyboard or mouse input, so without this the system
//! would dim and turn off the screen mid-game.

/// Holds the system's display sleep off while it is on.
#[derive(Default)]
pub struct KeepAwake {
    guard: Option<platform::Guard>,
    /// The system refused; tried again only after being turned off.
    failed: bool,
}

impl KeepAwake {
    pub fn set(&mut self, on: bool) {
        if !on {
            self.guard = None;
            self.failed = false;
            return;
        }
        if self.guard.is_some() || self.failed {
            return;
        }
        match platform::Guard::new() {
            Ok(guard) => self.guard = Some(guard),
            Err(error) => {
                self.failed = true;
                crate::diagnostics::event(
                    "power",
                    format_args!("Could not keep the display awake: {error:#}"),
                );
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use anyhow::{Result, ensure};
    use objc2_core_foundation::CFString;

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionCreateWithName(
            assertion_type: &CFString,
            level: u32,
            name: &CFString,
            id: *mut u32,
        ) -> i32;
        fn IOPMAssertionRelease(id: u32) -> i32;
    }

    const LEVEL_ON: u32 = 255;

    /// An IOKit power assertion against idle display sleep.
    pub struct Guard(u32);

    impl Guard {
        pub fn new() -> Result<Self> {
            let kind = CFString::from_static_str("PreventUserIdleDisplaySleep");
            let name = CFString::from_static_str("PlayPort preview");
            let mut id = 0;
            // SAFETY: both strings are valid CFStrings for the call, and `id`
            // is a valid place for IOKit to write the assertion id.
            let status = unsafe { IOPMAssertionCreateWithName(&kind, LEVEL_ON, &name, &mut id) };
            ensure!(
                status == 0,
                "IOPMAssertionCreateWithName returned {status:#x}"
            );
            Ok(Self(id))
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: the id came from a successful IOPMAssertionCreateWithName
            // and is released once.
            unsafe {
                IOPMAssertionRelease(self.0);
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use anyhow::{Result, ensure};
    use windows::Win32::System::Power::{
        ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    };

    /// The UI thread's execution state, set to keep the display on. It is
    /// tied to the thread, so it is set and cleared from the event loop.
    pub struct Guard;

    impl Guard {
        pub fn new() -> Result<Self> {
            // SAFETY: plain flags for the calling thread.
            let previous = unsafe {
                SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED)
            };
            ensure!(previous.0 != 0, "SetThreadExecutionState failed");
            Ok(Self)
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: plain flags for the calling thread; clears the request.
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS);
            }
        }
    }
}
