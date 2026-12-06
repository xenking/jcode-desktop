//! Presentation mapping (SVG bytes and palette color) for [`FileIcon`] values
//! produced by [`jcode_desktop_model::files_tree`].

use crate::theme::Palette;
use jcode_desktop_model::files_tree::FileIcon;

pub(super) fn icon_svg(icon: FileIcon) -> &'static [u8] {
    macro_rules! icon {
        ($name:literal) => {
            include_bytes!(concat!("../../../../../assets/icons/files/", $name, ".svg"))
        };
    }
    match icon {
        FileIcon::Folder { open: false } => icon!("folder"),
        FileIcon::Folder { open: true } => icon!("folder-open"),
        FileIcon::Rust | FileIcon::Python | FileIcon::Code => icon!("file-code"),
        FileIcon::Config => icon!("file-config"),
        FileIcon::Lock => icon!("lock"),
        FileIcon::Markdown => icon!("file-text"),
        FileIcon::Git => icon!("git"),
        FileIcon::Json => icon!("braces"),
        FileIcon::Shell => icon!("terminal"),
        FileIcon::File => icon!("file"),
    }
}

pub(super) fn icon_color(icon: FileIcon, theme: &Palette) -> gpui::Hsla {
    icon.hue()
        .map(|hue| gpui::hsla(hue / 360.0, 0.55, 0.58, 1.0))
        .unwrap_or_else(|| theme.TEXT_DIM.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_and_closed_folders_use_distinct_svgs() {
        assert_ne!(
            icon_svg(FileIcon::Folder { open: true }),
            icon_svg(FileIcon::Folder { open: false })
        );
    }
}
