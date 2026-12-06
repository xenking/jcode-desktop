//! GPUI-free git metadata behind the composer's Project and Branch popover:
//! the working directory's `HEAD`, how its output parses, and how a path reads
//! as a label.

use std::process::Stdio;

/// Summary of the working directory's git `HEAD`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitHeadInfo {
    pub branch: Option<String>,
    pub short_sha: Option<String>,
    pub author: Option<String>,
    pub relative_time: Option<String>,
}

impl GitHeadInfo {
    /// Compact metadata line: `<sha> · <author> · <relative_time>`.
    pub fn commit_summary(&self) -> Option<String> {
        let mut parts = Vec::with_capacity(3);
        if let Some(sha) = self.short_sha.as_deref().filter(|s| !s.is_empty()) {
            parts.push(sha);
        }
        if let Some(author) = self.author.as_deref().filter(|s| !s.is_empty()) {
            parts.push(author);
        }
        if let Some(rel) = self.relative_time.as_deref().filter(|s| !s.is_empty()) {
            parts.push(rel);
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

/// Parse the outputs of `git rev-parse --abbrev-ref HEAD` and
/// `git log -1 --format=%h%x1f%an%x1f%ar`.
pub fn parse_git_head_output(branch_out: &str, log_out: &str) -> Option<GitHeadInfo> {
    let raw_branch = branch_out.trim();
    let mut log_fields = log_out.trim().split('\x1f');
    let short_sha = log_fields
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let author = log_fields
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let relative_time = log_fields
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let branch = if raw_branch.is_empty() {
        None
    } else if raw_branch == "HEAD" {
        // Detached HEAD: show short SHA when available, else "HEAD".
        short_sha.clone().or_else(|| Some("HEAD".to_owned()))
    } else {
        Some(raw_branch.to_owned())
    };

    if branch.is_none() && short_sha.is_none() {
        return None;
    }

    Some(GitHeadInfo {
        branch,
        short_sha,
        author,
        relative_time,
    })
}

pub fn fetch_git_head_info(dir: &str) -> Option<GitHeadInfo> {
    let branch_out = std::process::Command::new("git")
        .args(["-C", dir, "rev-parse", "--abbrev-ref", "HEAD"])
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default();

    let log_out = std::process::Command::new("git")
        .args(["-C", dir, "log", "-1", "--format=%h%x1f%an%x1f%ar"])
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default();

    parse_git_head_output(&branch_out, &log_out)
}

/// Last path component. The full path is kept in the hover card.
pub fn location_label(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return "/".into();
    }
    let name = match trimmed.rsplit_once(['/', '\\']) {
        Some((_, name)) => name,
        None => return trimmed.into(),
    };
    name.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_git_head_output_handles_normal_detached_and_empty() {
        let info = parse_git_head_output("main\n", "a1b2c3d\x1fAlice\x1f2 hours ago\n").unwrap();
        assert_eq!(info.branch.as_deref(), Some("main"));
        assert_eq!(info.short_sha.as_deref(), Some("a1b2c3d"));
        assert_eq!(info.author.as_deref(), Some("Alice"));
        assert_eq!(info.relative_time.as_deref(), Some("2 hours ago"));
        assert_eq!(
            info.commit_summary().as_deref(),
            Some("a1b2c3d · Alice · 2 hours ago")
        );

        let detached =
            parse_git_head_output("HEAD\n", "deadbee\x1fBob\x1f5 minutes ago\n").unwrap();
        assert_eq!(detached.branch.as_deref(), Some("deadbee"));
        assert_eq!(detached.short_sha.as_deref(), Some("deadbee"));

        assert!(parse_git_head_output("", "").is_none());
    }

    #[test]
    fn a_branch_without_commits_keeps_its_name_and_has_no_summary() {
        let unborn = parse_git_head_output("main\n", "").unwrap();
        assert_eq!(unborn.branch.as_deref(), Some("main"));
        assert_eq!(unborn.commit_summary(), None);
        let bare = parse_git_head_output("HEAD\n", "").unwrap();
        assert_eq!(bare.branch.as_deref(), Some("HEAD"));
    }

    #[test]
    fn commit_summary_skips_empty_fields() {
        let info = GitHeadInfo {
            short_sha: Some("abc1234".into()),
            author: Some(String::new()),
            relative_time: Some("now".into()),
            ..GitHeadInfo::default()
        };
        assert_eq!(info.commit_summary().as_deref(), Some("abc1234 · now"));
    }

    #[test]
    fn location_label_only_shows_the_last_component() {
        let home = std::env::var("HOME").unwrap();
        assert_eq!(location_label(&format!("{home}/jcode")), "jcode");
        assert_eq!(location_label(&format!("{home}/src/jcode/")), "jcode");
        assert_eq!(location_label(&home), home.rsplit('/').next().unwrap());
        assert_eq!(location_label("/srv/app"), "app");
        assert_eq!(location_label("/"), "/");
        assert_eq!(location_label(r"D:\work\jcode\"), "jcode");
        assert_eq!(location_label(r"C:\repo"), "repo");
    }
}
