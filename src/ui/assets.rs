//! Assets: the Lucide icons NextCue draws (ISC license, see assets/icons/ui/LICENSE-LUCIDE),
//! embedded individually so the binary carries ~31 icons rather than the full catalog.
use gpui_kit::{AssetSource, Result, SharedString};
use std::borrow::Cow;

const ICONS: &[(&str, &[u8])] = &[
    ("icons/audio-lines.svg", include_bytes!("../../assets/icons/ui/audio-lines.svg")),
    ("icons/bot.svg", include_bytes!("../../assets/icons/ui/bot.svg")),
    ("icons/briefcase.svg", include_bytes!("../../assets/icons/ui/briefcase.svg")),
    ("icons/captions.svg", include_bytes!("../../assets/icons/ui/captions.svg")),
    ("icons/chevron-left.svg", include_bytes!("../../assets/icons/ui/chevron-left.svg")),
    ("icons/chevron-right.svg", include_bytes!("../../assets/icons/ui/chevron-right.svg")),
    ("icons/copy.svg", include_bytes!("../../assets/icons/ui/copy.svg")),
    ("icons/download.svg", include_bytes!("../../assets/icons/ui/download.svg")),
    ("icons/external-link.svg", include_bytes!("../../assets/icons/ui/external-link.svg")),
    ("icons/graduation-cap.svg", include_bytes!("../../assets/icons/ui/graduation-cap.svg")),
    ("icons/house.svg", include_bytes!("../../assets/icons/ui/house.svg")),
    ("icons/library.svg", include_bytes!("../../assets/icons/ui/library.svg")),
    ("icons/maximize-2.svg", include_bytes!("../../assets/icons/ui/maximize-2.svg")),
    ("icons/message-square.svg", include_bytes!("../../assets/icons/ui/message-square.svg")),
    ("icons/mic.svg", include_bytes!("../../assets/icons/ui/mic.svg")),
    ("icons/notebook-pen.svg", include_bytes!("../../assets/icons/ui/notebook-pen.svg")),
    ("icons/pause.svg", include_bytes!("../../assets/icons/ui/pause.svg")),
    ("icons/picture-in-picture-2.svg", include_bytes!("../../assets/icons/ui/picture-in-picture-2.svg")),
    ("icons/refresh-cw.svg", include_bytes!("../../assets/icons/ui/refresh-cw.svg")),
    ("icons/search.svg", include_bytes!("../../assets/icons/ui/search.svg")),
    ("icons/send-horizontal.svg", include_bytes!("../../assets/icons/ui/send-horizontal.svg")),
    ("icons/settings.svg", include_bytes!("../../assets/icons/ui/settings.svg")),
    ("icons/sparkles.svg", include_bytes!("../../assets/icons/ui/sparkles.svg")),
    ("icons/square-stop.svg", include_bytes!("../../assets/icons/ui/square-stop.svg")),
    ("icons/square.svg", include_bytes!("../../assets/icons/ui/square.svg")),
    ("icons/trash.svg", include_bytes!("../../assets/icons/ui/trash.svg")),
    ("icons/upload.svg", include_bytes!("../../assets/icons/ui/upload.svg")),
    ("icons/users.svg", include_bytes!("../../assets/icons/ui/users.svg")),
    ("icons/wand-sparkles.svg", include_bytes!("../../assets/icons/ui/wand-sparkles.svg")),
    ("icons/x.svg", include_bytes!("../../assets/icons/ui/x.svg")),
    ("icons/zap.svg", include_bytes!("../../assets/icons/ui/zap.svg")),
];

pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = ICONS.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        // Icons drawn inside library components come from the default set.
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut names = gpui_kit::assets::Assets.list(path)?;
        names.extend(
            ICONS
                .iter()
                .filter(|(name, _)| name.starts_with(path))
                .map(|(name, _)| SharedString::from(*name)),
        );
        Ok(names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::assets::IconName;

    #[test]
    fn every_icon_the_interface_uses_is_embedded() {
        for icon in [
            IconName::Sparkles, IconName::House, IconName::Library, IconName::AudioLines,
            IconName::PictureInPicture2, IconName::Briefcase, IconName::SquareStop, IconName::SendHorizontal,
        ] {
            let path = icon.path();
            let bytes = AppAssets.load(&path).unwrap().unwrap();
            assert!(bytes.starts_with(b"<svg"), "{path}");
        }
    }
}
