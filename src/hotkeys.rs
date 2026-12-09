//! Global shortcuts: while another window has the focus, Windows delivers
//! the keys registered here to a thread of their own, which passes each
//! action to the event loop. They are registered only while PlayPort's
//! window is not focused: with the focus, the window reads its own keys, and
//! a registered key would never reach the Shortcuts page to be changed.
//! Windows keeps F12 for debuggers and refuses it, as it does a key another
//! app registered first.

use std::{
    sync::mpsc::{Receiver, Sender, TryRecvError, channel},
    thread,
};

use windows::Win32::UI::{
    Input::KeyboardAndMouse::{
        HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey,
        UnregisterHotKey,
    },
    WindowsAndMessaging::{
        MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT, WM_HOTKEY,
    },
};
use winit::event_loop::EventLoopProxy;

use crate::{
    Event,
    keys::{Action, Mods},
};

type Wanted = Vec<(Action, egui::Key, Mods)>;

pub struct Hotkeys {
    wanted: Wanted,
    sender: Sender<Wanted>,
}

impl Hotkeys {
    pub fn new(proxy: EventLoopProxy<Event>) -> Self {
        let (sender, receiver) = channel();
        let spawned = thread::Builder::new()
            .name("global shortcuts".into())
            .spawn(move || run(&receiver, &proxy));
        if let Err(error) = spawned {
            crate::diagnostics::event(
                "shortcuts",
                format_args!("Global shortcuts are unavailable: {error}"),
            );
        }
        Self {
            wanted: Vec::new(),
            sender,
        }
    }

    /// Registers exactly these shortcuts, replacing the ones before.
    pub fn set(&mut self, wanted: Wanted) {
        if wanted != self.wanted {
            self.wanted.clone_from(&wanted);
            let _ = self.sender.send(wanted);
        }
    }
}

/// The Windows virtual-key code of a key a shortcut can use.
fn virtual_key(key: egui::Key) -> Option<u32> {
    use egui::Key;
    let name = key.name();
    if let [code @ (b'A'..=b'Z' | b'0'..=b'9')] = name.as_bytes() {
        return Some(u32::from(*code));
    }
    if let Some(number) = name
        .strip_prefix('F')
        .and_then(|number| number.parse::<u32>().ok())
        .filter(|number| (1..=24).contains(number))
    {
        return Some(0x6F + number);
    }
    Some(match key {
        Key::Backspace => 0x08,
        Key::Tab => 0x09,
        Key::Enter => 0x0D,
        Key::Space => 0x20,
        Key::PageUp => 0x21,
        Key::PageDown => 0x22,
        Key::End => 0x23,
        Key::Home => 0x24,
        Key::ArrowLeft => 0x25,
        Key::ArrowUp => 0x26,
        Key::ArrowRight => 0x27,
        Key::ArrowDown => 0x28,
        Key::Insert => 0x2D,
        Key::Delete => 0x2E,
        _ => return None,
    })
}

fn modifiers(mods: Mods) -> HOT_KEY_MODIFIERS {
    let mut flags = MOD_NOREPEAT;
    if mods.ctrl {
        flags |= MOD_CONTROL;
    }
    if mods.shift {
        flags |= MOD_SHIFT;
    }
    if mods.alt {
        flags |= MOD_ALT;
    }
    flags
}

/// Registers what the channel asks for and reports each press, until the
/// sender is dropped. Hotkeys belong to the thread that registered them.
fn run(receiver: &Receiver<Wanted>, proxy: &EventLoopProxy<Event>) {
    let mut registered: Vec<Action> = Vec::new();
    loop {
        let mut latest = None;
        loop {
            match receiver.try_recv() {
                Ok(wanted) => latest = Some(wanted),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    unregister(&mut registered);
                    return;
                }
            }
        }
        if let Some(wanted) = latest {
            unregister(&mut registered);
            let mut refused = Vec::new();
            for (action, key, mods) in wanted {
                let id = registered.len() as i32 + 1;
                let done = virtual_key(key).is_some_and(|code| {
                    // SAFETY: registers a hotkey for this thread's queue.
                    unsafe { RegisterHotKey(None, id, modifiers(mods), code) }.is_ok()
                });
                if done {
                    registered.push(action);
                } else {
                    refused.push(action);
                }
            }
            crate::diagnostics::event(
                "shortcuts",
                format_args!(
                    "Global shortcuts registered={} refused={refused:?}",
                    registered.len()
                ),
            );
            let _ = proxy.send_event(Event::GlobalShortcutsRefused(refused));
        }
        // SAFETY: waits for a message in this thread's queue, or 50 ms.
        unsafe { MsgWaitForMultipleObjects(None, false, 50, QS_ALLINPUT) };
        let mut message = MSG::default();
        // SAFETY: reads this thread's own queue into a local message.
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            if message.message == WM_HOTKEY
                && let Some(action) = message
                    .wParam
                    .0
                    .checked_sub(1)
                    .and_then(|index| registered.get(index))
            {
                let _ = proxy.send_event(Event::GlobalShortcut(*action));
            }
        }
    }
}

fn unregister(registered: &mut Vec<Action>) {
    for index in 0..registered.len() {
        // SAFETY: releases a hotkey this thread registered.
        let _ = unsafe { UnregisterHotKey(None, index as i32 + 1) };
    }
    registered.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_map_to_windows_virtual_keys() {
        assert_eq!(virtual_key(egui::Key::A), Some(0x41));
        assert_eq!(virtual_key(egui::Key::Num7), Some(0x37));
        assert_eq!(virtual_key(egui::Key::F1), Some(0x70));
        assert_eq!(virtual_key(egui::Key::F12), Some(0x7B));
        assert_eq!(virtual_key(egui::Key::F24), Some(0x87));
        assert_eq!(virtual_key(egui::Key::Space), Some(0x20));
        assert_eq!(virtual_key(egui::Key::Escape), None);
        let flags = modifiers(Mods {
            ctrl: true,
            shift: false,
            alt: true,
        });
        assert_eq!(flags, MOD_NOREPEAT | MOD_CONTROL | MOD_ALT);
    }
}
