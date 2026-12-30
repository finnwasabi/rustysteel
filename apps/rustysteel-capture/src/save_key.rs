//! Compatibility for the configured save shortcut while its recorded game has focus.
//! Windows' normal registered hotkey remains primary. Some games consume it without
//! delivering WM_HOTKEY. Only the configured key and its modifiers are queried; no
//! hook, keyboard stream, injection, or game-process access is used.
use rustysteel_common::{hotkey, log};
use windows::Win32::{
    Foundation::HWND,
    System::SystemInformation::GetTickCount,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN,
            VK_SHIFT,
        },
        WindowsAndMessaging::GetForegroundWindow,
    },
};

pub const CHECK_MS: u32 = 15;
const DUPLICATE_MS: u32 = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Message,
    State,
}

pub struct SaveKey {
    chord: Option<(HOT_KEY_MODIFIERS, u32)>,
    registered: bool,
    // Require release before accepting a key already held when the game gains focus.
    down: bool,
    last: Option<(Source, u32)>,
}

impl SaveKey {
    pub fn new(text: &str) -> Self {
        Self {
            chord: hotkey::parse(text),
            registered: false,
            down: true,
            last: None,
        }
    }

    pub fn registered(&mut self, yes: bool) {
        if self.registered != yes {
            self.down = true;
        }
        self.registered = yes;
    }

    pub fn focused(&mut self, window: Option<HWND>) -> bool {
        // SAFETY: this only reads the current foreground window.
        let active = self.registered && self.chord.is_some() && window.is_some_and(|w| unsafe { GetForegroundWindow() == w });
        if !active {
            self.down = true;
        }
        active
    }

    // Both paths may report one physical press. WM_HOTKEY's message timestamp,
    // rather than when we receive it, also handles a delayed message.
    fn accept(&mut self, source: Source, tick: u32) -> bool {
        if let Some((other, previous)) = self.last {
            if source != other && tick.wrapping_sub(previous).min(previous.wrapping_sub(tick)) <= DUPLICATE_MS {
                return false;
            }
        }
        self.last = Some((source, tick));
        true
    }

    pub fn message(&mut self, tick: u32) -> bool {
        if self.accept(Source::Message, tick) {
            log!("save shortcut: Windows hotkey");
            true
        } else {
            false
        }
    }

    fn edge(&mut self, down: bool) -> bool {
        let fresh = down && !self.down;
        self.down = down;
        fresh
    }

    fn matches(&self, modifiers: HOT_KEY_MODIFIERS) -> bool {
        self.chord.is_some_and(|(wanted, _)| wanted.0 & !MOD_NOREPEAT.0 == modifiers.0)
    }

    pub fn sample(&mut self) -> bool {
        let Some((_, key)) = self.chord else { return false };
        // SAFETY: GetAsyncKeyState reads only the requested virtual key. The high
        // bit is the current state; the unreliable "pressed since last call" bit
        // is not used. The caller restricts sampling to the recorded game's focus.
        let pressed = |key| unsafe { GetAsyncKeyState(key as i32) < 0 };
        if !self.edge(pressed(key)) {
            return false;
        }
        // Only inspect modifiers on a fresh press of the configured key.
        let mut modifiers = HOT_KEY_MODIFIERS(0);
        for (vk, flag) in [(VK_MENU, MOD_ALT), (VK_CONTROL, MOD_CONTROL), (VK_SHIFT, MOD_SHIFT)] {
            if pressed(vk.0 as u32) {
                modifiers |= flag;
            }
        }
        if pressed(VK_LWIN.0 as u32) || pressed(VK_RWIN.0 as u32) {
            modifiers |= MOD_WIN;
        }
        // SAFETY: GetTickCount uses the same wrapping time base as MSG.time.
        if self.matches(modifiers) && self.accept(Source::State, unsafe { GetTickCount() }) {
            log!("save shortcut: game compatibility");
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_new_press_and_exact_modifiers_match() {
        let mut s = SaveKey::new("Alt+S");
        s.registered(true);
        assert!(!s.edge(true)); // already held at registration
        assert!(!s.edge(false));
        assert!(s.edge(true));
        assert!(!s.edge(true)); // no auto-repeat
        assert!(s.matches(MOD_ALT));
        assert!(!s.matches(MOD_ALT | MOD_SHIFT));
        assert!(!s.matches(HOT_KEY_MODIFIERS(0)));
        assert!(!s.edge(false));
        assert!(s.edge(true));
        s.registered(false);
        assert!(!s.focused(None)); // disabled / not a recording game
        assert!(!s.edge(true)); // cannot re-arm with a held key
    }

    #[test]
    fn native_and_compatibility_do_not_save_twice() {
        let mut s = SaveKey::new("Alt+S");
        assert!(s.accept(Source::Message, 1000));
        assert!(!s.accept(Source::State, 1015));
        assert!(s.accept(Source::Message, 1030)); // two native events are distinct
        assert!(s.accept(Source::State, 2000)); // missing Windows message
        assert!(!s.accept(Source::Message, 1990)); // queued native message arrives late
        assert!(s.accept(Source::State, 2200));
    }

    #[test]
    fn dedup_handles_the_windows_tick_wrap() {
        let mut s = SaveKey::new("Ctrl+Shift+F9");
        assert!(s.matches(MOD_CONTROL | MOD_SHIFT));
        assert!(!s.matches(MOD_CONTROL));
        assert!(s.accept(Source::State, u32::MAX - 2));
        assert!(!s.accept(Source::Message, 2));
        assert!(s.accept(Source::Message, 150));
    }
}
