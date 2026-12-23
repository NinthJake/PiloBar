//! Keyboard input for the launcher: the compositor's keymap (via
//! libxkbcommon) and key repeat at the rate/delay the compositor asks for.
//!
//! Adapted from xiq (MIT).

use std::os::fd::OwnedFd;
use std::time::{Duration, Instant};

use xkbcommon::xkb;

use crate::app::input::Key;

pub struct Keyboard {
    ctx: xkb::Context,
    keymap: Option<xkb::Keymap>,
    state: Option<xkb::State>,
    /// Repeats per second (0 = no repeat) and delay before the first.
    rate: i32,
    delay: Duration,
    /// The key being held and when it next repeats.
    held: Option<(u32, Instant)>,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self {
            ctx: xkb::Context::new(xkb::CONTEXT_NO_FLAGS),
            keymap: None,
            state: None,
            rate: 25,
            delay: Duration::from_millis(600),
            held: None,
        }
    }
}

impl Keyboard {
    /// `wl_keyboard.keymap` (xkb v1 text format).
    pub fn set_keymap(&mut self, fd: OwnedFd, size: u32) {
        let km = unsafe {
            xkb::Keymap::new_from_fd(
                &self.ctx,
                fd,
                size as usize,
                xkb::KEYMAP_FORMAT_TEXT_V1,
                xkb::KEYMAP_COMPILE_NO_FLAGS,
            )
        };
        match km {
            Ok(Some(km)) => {
                self.state = Some(xkb::State::new(&km));
                self.keymap = Some(km);
            }
            _ => eprintln!("pilo: couldn't load the keymap"),
        }
    }

    /// `wl_keyboard.modifiers` (also carries the active layout group).
    pub fn set_modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        if let Some(s) = self.state.as_mut() {
            s.update_mask(depressed, latched, locked, 0, 0, group);
        }
    }

    /// `wl_keyboard.repeat_info`.
    pub fn set_repeat(&mut self, rate: i32, delay: i32) {
        self.rate = rate.max(0);
        self.delay = Duration::from_millis(delay.max(0) as u64);
    }

    /// A key went down (`key` = evdev code). Starts repeat if the key repeats.
    pub fn press(&mut self, key: u32) -> Option<Key> {
        let k = self.translate(key);
        let repeats = self
            .keymap
            .as_ref()
            .is_some_and(|m| m.key_repeats(xkb::Keycode::new(key + 8)));
        self.held =
            (k.is_some() && repeats && self.rate > 0).then(|| (key, Instant::now() + self.delay));
        k
    }

    pub fn release(&mut self, key: u32) {
        if self.held.is_some_and(|(k, _)| k == key) {
            self.held = None;
        }
    }

    /// Keyboard focus left: stop repeating; modifiers are unknown now.
    pub fn leave(&mut self) {
        self.held = None;
        self.set_modifiers(0, 0, 0, 0);
    }

    /// Caps Lock is on.
    pub fn caps(&self) -> bool {
        self.state
            .as_ref()
            .is_some_and(|s| s.mod_name_is_active(xkb::MOD_NAME_CAPS, xkb::STATE_MODS_LOCKED))
    }

    /// Ctrl is held (known only while one of our surfaces has keyboard
    /// focus — a widget gets it when clicked).
    pub fn ctrl(&self) -> bool {
        self.state
            .as_ref()
            .is_some_and(|s| s.mod_name_is_active(xkb::MOD_NAME_CTRL, xkb::STATE_MODS_EFFECTIVE))
    }

    /// Shift is held (the sidebar's sliders take 10 % steps with it).
    pub fn shift(&self) -> bool {
        self.state
            .as_ref()
            .is_some_and(|s| s.mod_name_is_active(xkb::MOD_NAME_SHIFT, xkb::STATE_MODS_EFFECTIVE))
    }

    /// Whether a key is held (the loop must keep waking for repeats).
    pub fn repeating(&self) -> bool {
        self.held.is_some()
    }

    /// Repeats that are due now (several if the loop was late).
    pub fn due(&mut self, now: Instant) -> Vec<Key> {
        let mut out = Vec::new();
        let Some((key, mut next)) = self.held else {
            return out;
        };
        let every = Duration::from_secs_f64(1.0 / self.rate.max(1) as f64);
        while next <= now && out.len() < 8 {
            if let Some(k) = self.translate(key) {
                out.push(k);
            }
            next += every;
        }
        self.held = Some((key, next));
        out
    }

    fn translate(&self, key: u32) -> Option<Key> {
        use xkb::keysyms as ks;
        let s = self.state.as_ref()?;
        let code = xkb::Keycode::new(key + 8);
        let sym = s.key_get_one_sym(code).raw();
        let ctrl = s.mod_name_is_active(xkb::MOD_NAME_CTRL, xkb::STATE_MODS_EFFECTIVE);
        let shift = s.mod_name_is_active(xkb::MOD_NAME_SHIFT, xkb::STATE_MODS_EFFECTIVE);
        Some(match sym {
            ks::KEY_Return | ks::KEY_KP_Enter => Key::Enter,
            ks::KEY_Escape => Key::Escape,
            ks::KEY_BackSpace if ctrl => Key::BackWord,
            ks::KEY_BackSpace => Key::Backspace,
            ks::KEY_Delete | ks::KEY_KP_Delete => Key::Delete,
            ks::KEY_Left | ks::KEY_KP_Left => Key::Left,
            ks::KEY_Right | ks::KEY_KP_Right => Key::Right,
            ks::KEY_Up | ks::KEY_KP_Up => Key::Up,
            ks::KEY_Down | ks::KEY_KP_Down => Key::Down,
            ks::KEY_Home | ks::KEY_KP_Home => Key::Home,
            ks::KEY_End | ks::KEY_KP_End => Key::End,
            ks::KEY_Page_Up | ks::KEY_KP_Page_Up => Key::PageUp,
            ks::KEY_Page_Down | ks::KEY_KP_Page_Down => Key::PageDown,
            ks::KEY_ISO_Left_Tab => Key::BackTab,
            ks::KEY_Tab if shift => Key::BackTab,
            ks::KEY_Tab => Key::Tab,
            // Emacs/readline-style editing and vim-ish list movement.
            ks::KEY_w if ctrl => Key::BackWord,
            ks::KEY_d if ctrl => Key::Delete,
            ks::KEY_u if ctrl => Key::BackAll,
            ks::KEY_h if ctrl => Key::Backspace,
            ks::KEY_n | ks::KEY_j if ctrl => Key::Down,
            // The launcher's pin toggle; elsewhere it is Up (`on_key`).
            ks::KEY_p if ctrl => Key::Pin,
            ks::KEY_k if ctrl => Key::Up,
            ks::KEY_a if ctrl => Key::Home,
            ks::KEY_e if ctrl => Key::End,
            _ if ctrl => return None,
            _ => {
                let text = s.key_get_utf8(code);
                if text.is_empty() || text.chars().any(char::is_control) {
                    return None;
                }
                Key::Text(text)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_reaches_text_fields_as_text() {
        let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let km = xkb::Keymap::new_from_names(
            &ctx,
            "",
            "",
            "us",
            "",
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .expect("a us keymap");
        let mut kb = Keyboard::default();
        kb.state = Some(xkb::State::new(&km));
        // Linux evdev KEY_SPACE = 57 falls through to text, never a special key.
        assert_eq!(kb.translate(57), Some(Key::Text(" ".to_string())));
    }
}
