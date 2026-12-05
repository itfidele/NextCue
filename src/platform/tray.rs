//! Menu-bar / system-tray controls, so NextCue keeps running with its window closed.
//! Audio only starts after an explicit choice here, a shortcut, or an enabled
//! meeting action.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Show,
    Hide,
    Settings,
    MeetingTrigger,
    Listen,
    Notes,
    Answers,
    Pause,
    Quit,
}

const ITEMS: &[(&str, &str, TrayAction)] = &[
    ("nextcue-show", "Show NextCue", TrayAction::Show),
    ("nextcue-hide", "Hide NextCue", TrayAction::Hide),
    ("nextcue-meeting", "Run meeting trigger", TrayAction::MeetingTrigger),
    ("nextcue-listen", "Start listening", TrayAction::Listen),
    ("nextcue-notes", "Take meeting notes", TrayAction::Notes),
    ("nextcue-answers", "Answer questions", TrayAction::Answers),
    ("nextcue-pause", "Pause listening", TrayAction::Pause),
    ("nextcue-settings", "Settings…", TrayAction::Settings),
    ("nextcue-quit", "Quit NextCue", TrayAction::Quit),
];

pub fn action_for(id: &str) -> Option<TrayAction> {
    ITEMS
        .iter()
        .find(|(item, _, _)| *item == id)
        .map(|(_, _, action)| *action)
}

#[cfg(not(target_os = "linux"))]
mod native {
    use super::*;
    use tray_icon::{
        menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
        Icon, TrayIcon, TrayIconBuilder,
    };

    pub struct Tray {
        _icon: TrayIcon,
        status: MenuItem,
    }

    fn icon() -> Result<Icon, String> {
        let decoder = png::Decoder::new(std::io::Cursor::new(include_bytes!(
            "../../assets/icons/32x32.png"
        )));
        let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
        let mut buffer = vec![0; reader.output_buffer_size()];
        let info = reader
            .next_frame(&mut buffer)
            .map_err(|error| error.to_string())?;
        buffer.truncate(info.buffer_size());
        let rgba = match info.color_type {
            png::ColorType::Rgba => buffer,
            png::ColorType::Rgb => buffer
                .chunks_exact(3)
                .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
                .collect(),
            _ => return Err("Unsupported tray icon format.".into()),
        };
        Icon::from_rgba(rgba, info.width, info.height).map_err(|error| error.to_string())
    }

    impl Tray {
        /// Must run on the main thread after the application has launched.
        pub fn new(on_action: impl Fn(TrayAction) + Send + Sync + 'static) -> Result<Self, String> {
            let status = MenuItem::with_id("nextcue-status", "NextCue · Paused", false, None);
            let menu = Menu::new();
            let item = |index: usize| {
                let (id, label, _) = ITEMS[index];
                MenuItem::with_id(id, label, true, None)
            };
            let separator = PredefinedMenuItem::separator;
            menu.append_items(&[
                &status,
                &separator(),
                &item(0),
                &item(1),
                &separator(),
                &item(2),
                &item(3),
                &item(4),
                &item(5),
                &item(6),
                &separator(),
                &item(7),
                &item(8),
            ])
            .map_err(|error| error.to_string())?;
            MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
                if let Some(action) = action_for(event.id.as_ref()) {
                    on_action(action);
                }
            })));
            let icon = TrayIconBuilder::new()
                .with_id("nextcue-assistant")
                .with_icon(icon()?)
                .with_tooltip("NextCue — desktop assistant")
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(true)
                .build()
                .map_err(|error| error.to_string())?;
            Ok(Self { _icon: icon, status })
        }

        pub fn set_status(&self, label: &str) {
            self.status.set_text(label);
            let _ = self._icon.set_tooltip(Some(label));
        }
    }
}

#[cfg(target_os = "linux")]
mod native {
    use super::*;

    /// Linux desktops need a GTK loop for tray icons; NextCue does not run one, so
    /// closing the window quits and shortcuts provide hide/show instead.
    pub struct Tray;

    impl Tray {
        pub fn new(_on_action: impl Fn(TrayAction) + Send + Sync + 'static) -> Result<Self, String> {
            Err("The system tray is not available on Linux; closing the window quits NextCue.".into())
        }

        pub fn set_status(&self, _label: &str) {}
    }
}

pub use native::Tray;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_menu_item_maps_to_one_action() {
        for (id, _, action) in ITEMS {
            assert_eq!(action_for(id), Some(*action));
        }
        assert_eq!(action_for("nextcue-status"), None);
        assert_eq!(action_for("unknown"), None);
    }
}
