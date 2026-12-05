//! Development aid (feature `screenshots`): visit every screen and save PNGs.
//!
//! `NEXTCUE_SCREENSHOT_DIR=/tmp/shots cargo run --features screenshots`
//! renders each page with the real GPU renderer, writes `<step>.png`, and quits.
use super::model::Page;
use super::Shell;
use crate::core::model::SessionMode;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub fn start(cx: &mut App) {
    let Some(directory) = std::env::var_os("NEXTCUE_SCREENSHOT_DIR").map(PathBuf::from) else {
        return;
    };
    let _ = std::fs::create_dir_all(&directory);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_millis(2_500)).await;
        let steps: [(&str, fn(&mut App)); 6] = [
            ("1-home", |cx| navigate(Page::Home, cx)),
            ("2-new-session", |cx| navigate(Page::NewSession(SessionMode::Interview), cx)),
            ("3-live", |cx| {
                let model = cx.global::<Shell>().model.clone();
                let first = model.read(cx).sessions.first().map(|session| session.id.clone());
                if let Some(id) = first {
                    model.update(cx, |model, cx| model.open_session(&id, cx));
                }
            }),
            ("4-library", |cx| navigate(Page::Library, cx)),
            ("5-settings", |cx| navigate(Page::Settings, cx)),
            ("6-overlay", |cx| {
                let model = cx.global::<Shell>().model.clone();
                let first = model.read(cx).sessions.first().map(|session| session.id.clone());
                if let Some(id) = first {
                    model.update(cx, |model, cx| model.open_session(&id, cx));
                }
                if std::env::var_os("NEXTCUE_TOUR_SKIP_OVERLAY").is_none() {
                    super::set_overlay(true, cx);
                }
            }),
        ];
        for (name, step) in steps {
            cx.update(step);
            cx.background_executor().timer(Duration::from_millis(1_500)).await;
            // Capture reads the last drawn frame; make sure the current page was drawn.
            let overlay = name == "6-overlay";
            cx.update(|cx| refresh(overlay, cx));
            cx.background_executor().timer(Duration::from_millis(300)).await;
            cx.update(|cx| capture(name, &directory, overlay, cx));
        }
        // Optional end-to-end check: ask a question and capture the streamed answer.
        if let Ok(question) = std::env::var("NEXTCUE_TOUR_ASK") {
            cx.update(|cx| {
                super::set_overlay(false, cx);
                let model = cx.global::<Shell>().model.clone();
                model.update(cx, |model, cx| model.ask(question, cx));
            });
            let mut captured = false;
            for _ in 0..200 {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let (streaming, done, first) = cx.update(|cx| {
                    let model = cx.global::<Shell>().model.read(cx);
                    let generation = model.generation.as_ref();
                    (
                        generation.is_some_and(|g| !g.text.is_empty()),
                        generation.is_none(),
                        generation.and_then(|g| g.first_token),
                    )
                });
                if streaming && !captured {
                    captured = true;
                    eprintln!("tour: first word after {first:?}");
                    cx.update(|cx| refresh(false, cx));
                    cx.background_executor().timer(Duration::from_millis(150)).await;
                    cx.update(|cx| capture("7-streaming", &directory, false, cx));
                }
                if done {
                    break;
                }
            }
            cx.update(|cx| refresh(false, cx));
            cx.background_executor().timer(Duration::from_millis(600)).await;
            cx.update(|cx| {
                let model = cx.global::<Shell>().model.read(cx);
                if let Some(answer) = model.selected_session().and_then(|session| session.answers.last()) {
                    eprintln!(
                        "tour: answer saved, first word {:?} ms, total {:?} ms, {} chars",
                        answer.first_token_ms,
                        answer.duration_ms,
                        answer.text.len()
                    );
                }
                capture("8-answered", &directory, false, cx);
            });
        }
        cx.update(super::quit);
    })
    .detach();
}

fn refresh(overlay: bool, cx: &mut App) {
    if std::env::var_os("NEXTCUE_TOUR_NO_REFRESH").is_some() {
        return;
    }
    let shell = cx.global::<Shell>();
    if let Some(window) = if overlay { shell.overlay } else { shell.main } {
        let _ = window.update(cx, |_, window, _| window.refresh());
    }
}

fn capture(name: &str, directory: &Path, overlay: bool, cx: &mut App) {
    let windows: Vec<_> = cx.windows().iter().map(|window| window.window_id()).collect();
    let shell = cx.global::<Shell>();
    let state = shell.model.read(cx);
    eprintln!(
        "tour: {name}: windows {windows:?}, main {:?}, overlay {:?}, page {:?}, selected {}",
        shell.main.map(|w| w.window_id()),
        shell.overlay.map(|w| w.window_id()),
        state.page,
        state.selected.is_some()
    );
    let Some(window) = (if overlay { shell.overlay } else { shell.main }) else {
        eprintln!("tour: no window for {name}");
        return;
    };
    match window.update(cx, |_, window, _| window.render_to_image()) {
        Ok(Ok(image)) => {
            if let Err(error) = save_png(&directory.join(format!("{name}.png")), &image) {
                eprintln!("tour: cannot save {name}: {error}");
            }
        }
        Ok(Err(error)) => eprintln!("tour: cannot render {name}: {error}"),
        Err(error) => eprintln!("tour: cannot reach the window for {name}: {error}"),
    }
}

fn navigate(page: Page, cx: &mut App) {
    let model = cx.global::<Shell>().model.clone();
    model.update(cx, |model, cx| model.navigate(page, cx));
}

fn save_png(path: &Path, image: &image::RgbaImage) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|error| error.to_string())?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), image.width(), image.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
    writer
        .write_image_data(image.as_raw())
        .map_err(|error| error.to_string())
}
