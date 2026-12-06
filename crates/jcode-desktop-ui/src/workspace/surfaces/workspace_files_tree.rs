//! GPUI-free rules behind the Files panel tree: which icon a row shows and how
//! single-child folder chains fold into one compact row.

use std::path::{Path, PathBuf};

/// The glyph a Files panel row draws before its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FileIcon {
    Folder { open: bool },
    Rust,
    Config,
    Lock,
    Markdown,
    Git,
    Json,
    Python,
    Shell,
    Code,
    File,
}

impl FileIcon {
    /// Classifies a file by its name, then by its extension.
    pub(super) fn for_file(name: &str) -> Self {
        let lower = name.to_ascii_lowercase();
        match lower.as_str() {
            ".gitignore" | ".gitattributes" | ".gitmodules" | ".gitkeep" => return Self::Git,
            "package-lock.json" | "flake.lock" => return Self::Lock,
            "readme" | "license" | "changelog" => return Self::Markdown,
            "dockerfile" | "makefile" | "justfile" => return Self::Config,
            _ => {}
        }
        let Some((_, extension)) = lower.rsplit_once('.').filter(|(stem, _)| !stem.is_empty())
        else {
            return Self::File;
        };
        match extension {
            "rs" => Self::Rust,
            "toml" | "yaml" | "yml" | "ini" | "cfg" | "conf" | "env" => Self::Config,
            "lock" => Self::Lock,
            "md" | "mdx" | "markdown" | "txt" | "rst" => Self::Markdown,
            "json" | "jsonc" | "json5" => Self::Json,
            "py" | "pyi" => Self::Python,
            "sh" | "bash" | "zsh" | "fish" => Self::Shell,
            "c" | "h" | "cc" | "cpp" | "hpp" | "go" | "js" | "jsx" | "ts" | "tsx" | "swift"
            | "java" | "kt" | "rb" | "lua" | "html" | "css" | "scss" | "sql" | "zig" => {
                Self::Code
            }
            _ => Self::File,
        }
    }

    pub(super) fn svg(self) -> &'static [u8] {
        macro_rules! icon {
            ($name:literal) => {
                include_bytes!(concat!("../../../../../assets/icons/files/", $name, ".svg"))
            };
        }
        match self {
            Self::Folder { open: false } => icon!("folder"),
            Self::Folder { open: true } => icon!("folder-open"),
            Self::Rust | Self::Python | Self::Code => icon!("file-code"),
            Self::Config => icon!("file-config"),
            Self::Lock => icon!("lock"),
            Self::Markdown => icon!("file-text"),
            Self::Git => icon!("git"),
            Self::Json => icon!("braces"),
            Self::Shell => icon!("terminal"),
            Self::File => icon!("file"),
        }
    }

    /// A hue in degrees for type-tinted glyphs; `None` keeps the dim text color.
    pub(super) fn hue(self) -> Option<f32> {
        match self {
            Self::Rust => Some(22.0),
            Self::Git => Some(10.0),
            Self::Json => Some(45.0),
            Self::Markdown => Some(210.0),
            Self::Python => Some(200.0),
            Self::Shell => Some(135.0),
            Self::Folder { .. } | Self::Config | Self::Lock | Self::Code | Self::File => None,
        }
    }
}

/// What a directory's loaded listing says about folding it into its parent row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Listing {
    /// Collapsed, or expanded but not read yet.
    Unknown,
    /// Expanded and read, containing exactly one entry, a directory.
    OnlyDirectory { path: PathBuf, label: String },
    /// Expanded and read, with anything else in it.
    Mixed,
}

/// A run of directories shown as one row such as `.github/workflows`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CompactChain {
    /// Every folded directory, outermost first. The last one is the row's own.
    pub(super) members: Vec<PathBuf>,
    pub(super) label: String,
}

/// The deepest chain of folders a directory row folds into.
///
/// Folding passes through each expanded directory whose only entry is another
/// directory, so only loaded listings fold and a collapsed leaf ends the row.
pub(super) fn compact_chain(
    start: &Path,
    label: &str,
    mut listing: impl FnMut(&Path) -> Listing,
) -> CompactChain {
    // Bounds pathological trees (symlink loops on remote hosts).
    const MAX_FOLDED: usize = 64;
    let mut members = vec![start.to_path_buf()];
    let mut label = label.to_owned();
    while members.len() < MAX_FOLDED {
        let Some(current) = members.last() else { break };
        let Listing::OnlyDirectory { path, label: child } = listing(current) else {
            break;
        };
        label.push('/');
        label.push_str(&child);
        members.push(path);
    }
    CompactChain { members, label }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn chain(listings: &HashMap<PathBuf, (PathBuf, String)>, mixed: &[&str]) -> CompactChain {
        compact_chain(Path::new("/r/a"), "a", |path| {
            if let Some((child, label)) = listings.get(path) {
                Listing::OnlyDirectory {
                    path: child.clone(),
                    label: label.clone(),
                }
            } else if mixed.iter().any(|m| Path::new(m) == path) {
                Listing::Mixed
            } else {
                Listing::Unknown
            }
        })
    }

    #[test]
    fn compact_chain_folds_single_directory_runs() {
        let listings = HashMap::from([
            (PathBuf::from("/r/a"), (PathBuf::from("/r/a/b"), "b".to_owned())),
            (
                PathBuf::from("/r/a/b"),
                (PathBuf::from("/r/a/b/c"), "c".to_owned()),
            ),
        ]);
        let folded = chain(&listings, &["/r/a/b/c"]);
        assert_eq!(folded.label, "a/b/c");
        assert_eq!(folded.members.last(), Some(&PathBuf::from("/r/a/b/c")));
        assert_eq!(folded.members.len(), 3);
    }

    #[test]
    fn compact_chain_stops_at_mixed_or_unloaded_directories() {
        let mixed = chain(&HashMap::new(), &["/r/a"]);
        assert_eq!(mixed.label, "a");
        assert_eq!(mixed.members, vec![PathBuf::from("/r/a")]);
        let unknown = chain(&HashMap::new(), &[]);
        assert_eq!(unknown.label, "a");
        assert_eq!(unknown.members, vec![PathBuf::from("/r/a")]);
    }

    #[test]
    fn compact_chain_is_bounded_on_cycles() {
        let folded = compact_chain(Path::new("/loop"), "loop", |_| Listing::OnlyDirectory {
            path: PathBuf::from("/loop"),
            label: "loop".to_owned(),
        });
        assert_eq!(folded.members.len(), 64);
    }

    #[test]
    fn classifies_common_file_names() {
        let cases = [
            ("main.rs", FileIcon::Rust),
            ("Cargo.toml", FileIcon::Config),
            ("Cargo.lock", FileIcon::Lock),
            ("package-lock.json", FileIcon::Lock),
            ("README.md", FileIcon::Markdown),
            (".gitignore", FileIcon::Git),
            ("tsconfig.json", FileIcon::Json),
            ("screenshot.py", FileIcon::Python),
            ("install.SH", FileIcon::Shell),
            ("app.tsx", FileIcon::Code),
            ("notes", FileIcon::File),
            (".env", FileIcon::File),
            ("image.png", FileIcon::File),
        ];
        for (name, icon) in cases {
            assert_eq!(FileIcon::for_file(name), icon, "{name}");
        }
    }

    #[test]
    fn folders_and_plain_files_use_dim_glyphs() {
        assert_eq!(FileIcon::Folder { open: true }.hue(), None);
        assert_eq!(FileIcon::File.hue(), None);
        assert!(FileIcon::Rust.hue().is_some());
        assert_ne!(
            FileIcon::Folder { open: true }.svg(),
            FileIcon::Folder { open: false }.svg()
        );
    }
}
