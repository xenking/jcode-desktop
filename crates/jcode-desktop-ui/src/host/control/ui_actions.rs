//! Actions that views dispatch to their containers.
//!
//! Panels and the composer ask the workspace to open or close things by
//! dispatching these. They live here, not in `workspace`, so `panel` and
//! `input` do not depend on `workspace` (which depends on both). Keeping the
//! view layers acyclic is what lets them move into separate crates later.
//! `workspace` and `panel::shortcuts` re-export them under their old paths.
//!
//! Action names are unchanged: unit actions keep their `workspace` and
//! `panel_shortcuts` namespaces, and the data actions are un-namespaced.

use std::sync::Arc;

#[derive(Clone, PartialEq, gpui::Action)]
#[action(no_json)]
pub(crate) struct OpenDocumentFile {
    pub path: std::path::PathBuf,
    pub fragment: Option<String>,
    pub remote: Option<RemoteFileSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RemoteFileSource {
    pub session_id: String,
    pub root: std::path::PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<FileReferenceView>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FileReferenceView {
    pub line: Option<usize>,
}

/// Route Desktop-local slash commands to the workspace containing the source.
/// Raw input is retained so validation never silently drops command arguments.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(no_json)]
pub(crate) struct WorkspaceSlashCommand {
    pub source: gpui::EntityId,
    pub content: String,
}

/// Open the Accounts panel, optionally starting a login command.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(no_json)]
pub(crate) struct OpenAccounts {
    pub source: gpui::EntityId,
    pub login_command: Option<String>,
}

/// Open the read-only usage reset review for one provider, from `/reset`.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(no_json)]
pub(crate) struct OpenUsageReset {
    pub provider: crate::accounts::ResetProvider,
}

/// Commit, push, release and publish Desktop from the source panel's checkout.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(no_json)]
pub(crate) struct PublishDesktop {
    pub source: gpui::EntityId,
}

/// Open a `/btw` answer as its own chat instead of the side card.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(no_json)]
pub(crate) struct PromoteSideQuestion {
    pub source: gpui::EntityId,
    pub session: jcode_sdk::SessionInfo,
}

#[derive(Clone, PartialEq, gpui::Action)]
#[action(no_json)]
pub(crate) struct OpenFleetSession {
    pub target: jcode_desktop_openrig::fleet::HostTarget,
    pub native_id: String,
}

#[derive(Clone, PartialEq, gpui::Action)]
#[action(no_json)]
pub(crate) struct InspectFleetSeat {
    pub host_id: String,
    pub rig_id: String,
    pub seat_id: String,
}

/// Pick another folder for the source panel, from its location pill.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(no_json)]
pub(crate) struct SwitchDirectory {
    pub source: gpui::EntityId,
}

/// Open the change review for one tool call's proposed edits.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(no_json)]
pub(crate) struct OpenChangeReview {
    pub source: gpui::EntityId,
    // Each file header and its click handler share one tool-call payload.
    pub name: Arc<str>,
    pub input: Arc<str>,
    pub output: Arc<str>,
    pub selected: usize,
    pub done: bool,
    pub failed: bool,
}

impl OpenChangeReview {
    pub(crate) fn for_file(&self, selected: usize) -> Self {
        Self {
            selected,
            ..self.clone()
        }
    }
}

#[derive(Clone, PartialEq, gpui::Action)]
#[action(no_json)]
pub(crate) struct CloseChangeReview {
    pub panel: gpui::EntityId,
}

gpui::actions!(
    workspace,
    [
        OpenAppletShowcase,
        ClosePanel,
        ToggleOnboardingSimulator,
        OpenChangelog,
        OpenResume,
        ToggleFilesPanel,
        /// Full-height search across every stored session's titles and
        /// messages. Also bound to the sidebar's magnifier button.
        GlobalSearch,
    ]
);

// Kept in this leaf so workspace views do not depend on native menu setup.
gpui::actions!(
    application_menu,
    [
        OpenSettings,
        CheckForUpdates,
        About,
        Hide,
        HideOthers,
        ShowAll
    ]
);

gpui::actions!(
    panel_shortcuts,
    [
        JumpToLatest,
        JumpToLatestIfEmpty,
        BackgroundRunningTool,
        ToggleCleanChat,
        ToggleTodoPanel,
        GrowTodoPanel,
        ShrinkTodoPanel,
        FocusSkillSuggestion
    ]
);

/// Alt+B/Ctrl+B move the running tool to the background, matching the TUI.
/// Both chords are also composer word-motion keys, so the handler propagates
/// when no tool is running. Registered from `input::bind_keys` right after the
/// composer's own bindings so it outranks them at the same context depth.
pub(crate) fn background_tool_bindings() -> [gpui::KeyBinding; 4] {
    [
        gpui::KeyBinding::new("alt-b", BackgroundRunningTool, Some("ChatPanel")),
        gpui::KeyBinding::new("ctrl-b", BackgroundRunningTool, Some("ChatPanel")),
        gpui::KeyBinding::new(
            "alt-b",
            BackgroundRunningTool,
            Some("ChatPanel > PromptInput"),
        ),
        gpui::KeyBinding::new(
            "ctrl-b",
            BackgroundRunningTool,
            Some("ChatPanel > PromptInput"),
        ),
    ]
}
