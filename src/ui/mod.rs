//! Native GPU-rendered interface (GPUI). Windows are opened and closed on demand:
//! a hidden NextCue holds no window or GPU surface at all.
pub mod assets;
pub mod home;
pub mod library;
pub mod live;
pub mod model;
pub mod overlay;
pub mod settings;
pub mod theme;
#[cfg(feature = "screenshots")]
pub mod tour;
pub mod workspace;

use crate::core::Core;
use crate::platform::hotkeys::{HotkeyStatus, Hotkeys};
use crate::platform::tray::{Tray, TrayAction};
use gpui_kit::*;
use model::{AppModel, ModelEvent};
use std::cell::RefCell;

thread_local! {
    // Native tray and hotkey handles live on the main thread for the app's lifetime.
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
    static HOTKEYS: RefCell<Option<Hotkeys>> = const { RefCell::new(None) };
}

actions!(nextcue, [Quit, ToggleListening, OpenSettings, CloseWindow, NewInterview]);

enum PlatformEvent {
    Tray(TrayAction),
    Hotkey(u32),
}

/// Handles to open windows and the shared model.
pub struct Shell {
    pub model: Entity<AppModel>,
    main: Option<AnyWindowHandle>,
    overlay: Option<AnyWindowHandle>,
    quitting: bool,
    /// Windows are closing because the user hid NextCue (it keeps running).
    hiding: bool,
}

impl Global for Shell {}

pub fn set_tray_status(label: &str) {
    TRAY.with(|tray| {
        if let Some(tray) = tray.borrow().as_ref() {
            tray.set_status(label);
        }
    });
}

pub fn configure_hotkeys(answer: &str, visibility: &str, meeting: &str) -> Result<HotkeyStatus, String> {
    HOTKEYS.with(|hotkeys| match hotkeys.borrow_mut().as_mut() {
        Some(hotkeys) => hotkeys.configure(answer, visibility, meeting),
        None => Err("System-wide shortcuts are unavailable.".into()),
    })
}

pub fn run() {
    let (core, events) = match Core::new() {
        Ok(parts) => parts,
        Err(error) => {
            eprintln!("NextCue cannot start: {error}");
            std::process::exit(1);
        }
    };
    let loaded = core.store.load();
    let application = gpui_kit::application().with_assets(assets::AppAssets);
    application.on_reopen(show_main);
    application.run(move |cx: &mut App| {
            gpui_kit::init(cx);
            // Closing the window keeps NextCue in the tray when that is enabled.
            cx.set_quit_mode(QuitMode::Explicit);
            theme::apply(loaded.settings.theme, None, cx);
            let start_hidden = loaded.settings.start_hidden;
            let shortcuts = (
                loaded.settings.answer_shortcut.clone(),
                loaded.settings.visibility_shortcut.clone(),
                loaded.settings.meeting_shortcut.clone(),
            );
            let model = cx.new(|cx| AppModel::new(core.clone(), loaded, cx));
            cx.set_global(Shell {
                model: model.clone(),
                main: None,
                overlay: None,
                quitting: false,
                hiding: false,
            });

            // Tray menu and global shortcuts arrive on platform threads; forward them here.
            let (platform_tx, platform_rx) = async_channel::unbounded::<PlatformEvent>();
            let tray_tx = platform_tx.clone();
            let tray = Tray::new(move |action| {
                let _ = tray_tx.try_send(PlatformEvent::Tray(action));
            });
            let tray_available = tray.is_ok();
            TRAY.with(|slot| *slot.borrow_mut() = tray.ok());
            let hotkey_tx = platform_tx;
            HOTKEYS.with(|slot| {
                *slot.borrow_mut() = Some(Hotkeys::new(move |id| {
                    let _ = hotkey_tx.try_send(PlatformEvent::Hotkey(id));
                }))
            });
            let hotkeys = configure_hotkeys(&shortcuts.0, &shortcuts.1, &shortcuts.2).unwrap_or_default();
            model.update(cx, |model, cx| {
                model.tray_available = tray_available;
                model.hotkeys = hotkeys;
                model.update_tray(cx);
            });

            let pump_model = model.clone();
            cx.spawn(async move |cx| {
                while let Ok(event) = events.recv().await {
                    pump_model.update(cx, |model, cx| model.handle_core_event(event, cx));
                }
            })
            .detach();
            let platform_model = model.clone();
            cx.spawn(async move |cx| {
                while let Ok(event) = platform_rx.recv().await {
                    platform_model.update(cx, |model, cx| match event {
                        PlatformEvent::Tray(action) => model.handle_tray(action, cx),
                        PlatformEvent::Hotkey(id) => {
                            let action = HOTKEYS.with(|hotkeys| {
                                hotkeys.borrow().as_ref().and_then(|hotkeys| hotkeys.action_for(id))
                            });
                            if let Some(action) = action {
                                model.handle_hotkey(action, cx);
                            }
                        }
                    });
                }
            })
            .detach();
            cx.subscribe(&model, |_, event, cx| handle_model_event(*event, cx))
                .detach();

            cx.on_action(|_: &Quit, cx| quit(cx));
            cx.on_action(|_: &OpenSettings, cx| {
                let model = cx.global::<Shell>().model.clone();
                model.update(cx, |model, cx| model.navigate(model::Page::Settings, cx));
                show_main(cx);
            });
            cx.on_action(|_: &NewInterview, cx| {
                let model = cx.global::<Shell>().model.clone();
                model.update(cx, |model, cx| {
                    model.navigate(model::Page::NewSession(crate::core::model::SessionMode::Interview), cx)
                });
                show_main(cx);
            });
            let mac = cfg!(target_os = "macos");
            let key = |mac_key: &'static str, other: &'static str| if mac { mac_key } else { other };
            cx.bind_keys([
                KeyBinding::new(key("cmd-q", "ctrl-q"), Quit, None),
                KeyBinding::new(key("cmd-,", "ctrl-,"), OpenSettings, None),
                KeyBinding::new(key("cmd-n", "ctrl-n"), NewInterview, None),
                KeyBinding::new(key("cmd-w", "ctrl-w"), CloseWindow, Some("Workspace")),
                KeyBinding::new(key("cmd-l", "ctrl-l"), ToggleListening, Some("Workspace")),
            ]);
            cx.set_menus([Menu::new("NextCue").items([
                MenuItem::action("New interview", NewInterview),
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::separator(),
                MenuItem::action("Quit NextCue", Quit),
            ])]);
            cx.on_window_closed(|cx, id| window_closed(id, cx)).detach();

            if start_hidden && tray_available {
                cx.set_activation_policy(ActivationPolicy::Accessory);
            } else {
                show_main(cx);
            }
            #[cfg(feature = "screenshots")]
            tour::start(cx);
        });
}

fn handle_model_event(event: ModelEvent, cx: &mut App) {
    match event {
        ModelEvent::ShowMain => show_main(cx),
        ModelEvent::Hide => hide_all(cx),
        ModelEvent::ToggleVisibility => {
            let shell = cx.global::<Shell>();
            if shell.main.is_some() || shell.overlay.is_some() {
                hide_all(cx);
            } else {
                show_main(cx);
            }
        }
        ModelEvent::SetOverlay(open) => set_overlay(open, cx),
        ModelEvent::ToggleOverlay => {
            let open = cx.global::<Shell>().overlay.is_none();
            set_overlay(open, cx);
        }
        ModelEvent::Quit => quit(cx),
    }
}

pub fn show_main(cx: &mut App) {
    cx.set_activation_policy(ActivationPolicy::Regular);
    if let Some(handle) = cx.global::<Shell>().main {
        if handle.update(cx, |_, window, _| window.activate_window()).is_ok() {
            cx.activate(true);
            return;
        }
    }
    let model = cx.global::<Shell>().model.clone();
    let size = size(px(1180.), px(780.));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
        titlebar: Some(TitlebarOptions {
            title: Some("NextCue".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(16.), px(18.))),
        }),
        window_min_size: Some(gpui_kit::size(px(900.), px(620.))),
        app_id: Some(crate::core::APP_IDENTIFIER.into()),
        focus: true,
        show: true,
        ..WindowOptions::default()
    };
    match gpui_kit::open_window(options, cx, |window, cx| {
        let view = cx.new(|cx| workspace::Workspace::new(model.clone(), window, cx));
        window.on_window_should_close(cx, |_, cx| {
            let shell = cx.global::<Shell>();
            if shell.quitting {
                return true;
            }
            let model = shell.model.read(cx);
            if model.settings.run_in_background && model.tray_available {
                // Close to the tray; listening and the overlay keep working.
                true
            } else {
                cx.defer(quit);
                false
            }
        });
        view
    }) {
        Ok((handle, _)) => {
            cx.global_mut::<Shell>().main = Some(handle);
            cx.activate(true);
        }
        Err(error) => eprintln!("NextCue cannot open its window: {error}"),
    }
}

fn window_closed(id: WindowId, cx: &mut App) {
    let shell = cx.global_mut::<Shell>();
    if shell.main.is_some_and(|handle| handle.window_id() == id) {
        shell.main = None;
        let (hiding, quitting, model) = (shell.hiding, shell.quitting, shell.model.clone());
        let model = model.read(cx);
        let stays_running = model.settings.run_in_background && model.tray_available;
        if !hiding && !quitting && !stays_running {
            // Without a tray there would be no way back to a closed window.
            cx.defer(quit);
            return;
        }
        if cx.global::<Shell>().overlay.is_none() && !quitting {
            // No visible window: drop the Dock icon until NextCue is shown again.
            cx.set_activation_policy(ActivationPolicy::Accessory);
        }
    }
    let shell = cx.global_mut::<Shell>();
    if shell.overlay.is_some_and(|handle| handle.window_id() == id) {
        shell.overlay = None;
        let model = shell.model.clone();
        model.update(cx, |model, cx| {
            model.overlay_open = false;
            cx.notify();
        });
    }
}

fn close(handle: Option<AnyWindowHandle>, cx: &mut App) {
    if let Some(handle) = handle {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

pub fn hide_all(cx: &mut App) {
    let shell = cx.global_mut::<Shell>();
    let (main, overlay) = (shell.main, shell.overlay);
    shell.hiding = true;
    close(overlay, cx);
    close(main, cx);
    cx.global_mut::<Shell>().hiding = false;
}

pub fn set_overlay(open: bool, cx: &mut App) {
    let existing = cx.global::<Shell>().overlay;
    if !open {
        close(existing, cx);
        return;
    }
    if existing.is_some() {
        return;
    }
    let model = cx.global::<Shell>().model.clone();
    let card = size(px(400.), px(500.));
    let origin = cx
        .primary_display()
        .map(|display| {
            let area = display.visible_bounds();
            point(area.right() - card.width - px(24.), area.top() + px(48.))
        })
        .unwrap_or(point(px(40.), px(60.)));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(origin, card))),
        titlebar: None,
        kind: WindowKind::PopUp,
        focus: false,
        show: true,
        is_movable: true,
        app_owns_titlebar_drag: true,
        is_resizable: true,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        window_min_size: Some(gpui_kit::size(px(300.), px(220.))),
        ..WindowOptions::default()
    };
    match gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| overlay::Overlay::new(model.clone(), window, cx))
    }) {
        Ok((handle, _)) => {
            cx.global_mut::<Shell>().overlay = Some(handle);
            model.update(cx, |model, cx| {
                model.overlay_open = true;
                cx.notify();
            });
        }
        Err(error) => eprintln!("NextCue cannot open the overlay: {error}"),
    }
}

pub fn quit(cx: &mut App) {
    if cx.global::<Shell>().quitting {
        return;
    }
    cx.global_mut::<Shell>().quitting = true;
    let model = cx.global::<Shell>().model.clone();
    model.update(cx, |model, cx| {
        model.prepare_quit(cx);
        model.core.shutdown();
    });
    cx.quit();
}
