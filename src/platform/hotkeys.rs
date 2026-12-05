//! System-wide shortcuts. Ctrl/Command+Shift+H always shows or hides NextCue so
//! a hidden or click-through overlay can be recovered.
use crate::core::model::{DEFAULT_ANSWER_SHORTCUT, DEFAULT_MEETING_SHORTCUT, DEFAULT_VISIBILITY_SHORTCUT};
use global_hotkey::{
    hotkey::{Code, HotKey, Modifiers},
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyAction {
    /// Show the latest answer (or answer the latest question).
    Answer,
    /// Show or hide NextCue.
    Visibility,
    /// Run the configured meeting action.
    Meeting,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HotkeyStatus {
    pub answer: bool,
    pub visibility: bool,
    pub meeting: bool,
    pub emergency: bool,
}

impl HotkeyStatus {
    pub fn recovery_available(&self) -> bool {
        self.visibility || self.emergency
    }
}

pub fn parse_shortcut(value: &str, default: &str) -> Result<(String, HotKey), String> {
    let value = if value.trim().is_empty() {
        default
    } else {
        value.trim()
    };
    if value.len() > 100 {
        return Err("Use a shorter keyboard shortcut.".into());
    }
    let shortcut: HotKey = value
        .parse()
        .map_err(|_| "Use a valid shortcut, such as CommandOrControl+Shift+Space.".to_string())?;
    if !shortcut
        .mods
        .intersects(Modifiers::CONTROL | Modifiers::META | Modifiers::ALT)
    {
        return Err("Include Ctrl, Command, or Alt so normal typing stays available.".into());
    }
    let system_key = matches!(
        shortcut.key,
        Code::Escape | Code::Tab | Code::Delete | Code::Backspace
    );
    let primary_only = shortcut.mods == Modifiers::CONTROL || shortcut.mods == Modifiers::META;
    let app_key = shortcut.key == Code::Enter
        || (primary_only
            && matches!(
                shortcut.key,
                Code::KeyQ
                    | Code::KeyW
                    | Code::KeyH
                    | Code::KeyC
                    | Code::KeyV
                    | Code::KeyX
                    | Code::KeyZ
                    | Code::KeyA
            ));
    if system_key
        || app_key
        || (shortcut.key == Code::Space && !shortcut.mods.contains(Modifiers::SHIFT))
    {
        return Err(
            "Choose a shortcut that does not replace typing, navigation, or system controls.".into(),
        );
    }
    Ok((value.to_string(), shortcut))
}

fn emergency() -> HotKey {
    DEFAULT_VISIBILITY_SHORTCUT
        .parse()
        .expect("valid built-in shortcut")
}

/// Validate all three shortcuts together; they must differ from each other and
/// from the reserved hide/show shortcut.
pub fn validate_set(answer: &str, visibility: &str, meeting: &str) -> Result<[HotKey; 3], String> {
    let (_, answer) = parse_shortcut(answer, DEFAULT_ANSWER_SHORTCUT)?;
    let (_, visibility) = parse_shortcut(visibility, DEFAULT_VISIBILITY_SHORTCUT)?;
    let (_, meeting) = parse_shortcut(meeting, DEFAULT_MEETING_SHORTCUT)?;
    let reserved = emergency();
    if answer == visibility || answer == reserved {
        return Err("Use different shortcuts for answers and visibility. Ctrl/Command+Shift+H is reserved for hide/show.".into());
    }
    if meeting == answer || meeting == visibility || meeting == reserved {
        return Err("Use different shortcuts for answers, hide/show, and the meeting trigger. Ctrl/Command+Shift+H is reserved for hide/show.".into());
    }
    Ok([answer, visibility, meeting])
}

pub struct Hotkeys {
    manager: Option<GlobalHotKeyManager>,
    registered: Vec<(HotKey, HotkeyAction)>,
    status: HotkeyStatus,
}

impl Hotkeys {
    /// Must run on the main thread (macOS registers through the main run loop).
    /// Pressed shortcuts are delivered to `on_action` from the platform thread.
    pub fn new(on_event: impl Fn(u32) + Send + Sync + 'static) -> Self {
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                on_event(event.id);
            }
        }));
        Self {
            manager: GlobalHotKeyManager::new().ok(),
            registered: Vec::new(),
            status: HotkeyStatus::default(),
        }
    }

    pub fn status(&self) -> HotkeyStatus {
        self.status.clone()
    }

    pub fn action_for(&self, id: u32) -> Option<HotkeyAction> {
        self.registered
            .iter()
            .find(|(hotkey, _)| hotkey.id() == id)
            .map(|(_, action)| *action)
    }

    pub fn configure(&mut self, answer: &str, visibility: &str, meeting: &str) -> Result<HotkeyStatus, String> {
        let [answer, visibility, meeting] = validate_set(answer, visibility, meeting)?;
        let Some(manager) = self.manager.as_ref() else {
            return Err("System-wide shortcuts are unavailable on this desktop.".into());
        };
        for (hotkey, _) in self.registered.drain(..) {
            let _ = manager.unregister(hotkey);
        }
        let mut status = HotkeyStatus::default();
        let reserved = emergency();
        if manager.register(reserved).is_ok() {
            self.registered.push((reserved, HotkeyAction::Visibility));
            status.emergency = true;
        }
        if visibility == reserved {
            status.visibility = status.emergency;
        } else if manager.register(visibility).is_ok() {
            self.registered.push((visibility, HotkeyAction::Visibility));
            status.visibility = true;
        }
        if manager.register(answer).is_ok() {
            self.registered.push((answer, HotkeyAction::Answer));
            status.answer = true;
        }
        if manager.register(meeting).is_ok() {
            self.registered.push((meeting, HotkeyAction::Meeting));
            status.meeting = true;
        }
        self.status = status.clone();
        Ok(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_need_a_modifier_and_must_not_replace_system_keys() {
        assert!(parse_shortcut("CommandOrControl+Shift+Space", DEFAULT_ANSWER_SHORTCUT).is_ok());
        assert!(parse_shortcut("", DEFAULT_ANSWER_SHORTCUT).is_ok());
        assert!(parse_shortcut("Shift+A", DEFAULT_ANSWER_SHORTCUT).is_err());
        assert!(parse_shortcut("CommandOrControl+Q", DEFAULT_ANSWER_SHORTCUT).is_err());
        assert!(parse_shortcut("CommandOrControl+Space", DEFAULT_ANSWER_SHORTCUT).is_err());
        assert!(parse_shortcut("Alt+Tab", DEFAULT_ANSWER_SHORTCUT).is_err());
        assert!(parse_shortcut("not a shortcut", DEFAULT_ANSWER_SHORTCUT).is_err());
    }

    #[test]
    fn the_three_shortcuts_must_differ_and_respect_the_reserved_one() {
        assert!(validate_set(DEFAULT_ANSWER_SHORTCUT, DEFAULT_VISIBILITY_SHORTCUT, DEFAULT_MEETING_SHORTCUT).is_ok());
        assert!(validate_set(DEFAULT_VISIBILITY_SHORTCUT, "Alt+Shift+V", DEFAULT_MEETING_SHORTCUT).is_err());
        assert!(validate_set(DEFAULT_ANSWER_SHORTCUT, "Alt+Shift+V", DEFAULT_ANSWER_SHORTCUT).is_err());
    }
}
