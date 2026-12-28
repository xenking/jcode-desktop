//! Jcode Desktop's presentation-independent models, free of GPUI.
//!
//! `jcode-desktop-ui` re-exports these modules at its crate root, so UI code
//! keeps addressing them as `crate::diff_model`, `crate::learning`, and so on.
//! Test a change here with `justrust test -p jcode-desktop-model`.
//!
//! The files sit in directories by subject (diffs, platform, search, prompts,
//! text, transcript, usage) while the modules stay flat, so paths such as
//! `jcode_desktop_model::diff_model` do not change when a file moves.

#![deny(unsafe_code)]

pub mod citation_display;
#[path = "prompt/command_workflows.rs"]
pub mod command_workflows;
#[path = "usage/context_bar.rs"]
pub mod context_bar;
#[path = "search/context_files.rs"]
pub mod context_files;
#[path = "diff/patch.rs"]
pub mod diff;
#[path = "diff/model.rs"]
pub mod diff_model;
pub mod files_tree;
pub mod friendly_error;
#[path = "search/fs_probe.rs"]
pub mod fs_probe;
pub mod git_head;
#[path = "search/global.rs"]
pub mod global_search;
pub mod learning;
pub mod machine_state;
#[path = "text/markdown_file.rs"]
pub mod markdown_file;
#[path = "transcript/memory_card.rs"]
pub mod memory_card;
pub mod mermaid;
#[path = "transcript/message_rail.rs"]
pub mod message_rail;
pub mod model_sources;
pub mod pdf_render;
#[path = "platform/dirs.rs"]
pub mod platform_dirs;
#[path = "search/probe_cache.rs"]
pub mod probe_cache;
#[path = "prompt/completion.rs"]
pub mod prompt_completion;
pub mod prompt_media;
#[path = "transcript/rail_prompts.rs"]
pub mod rail_prompts;
#[path = "text/source_reflow.rs"]
pub mod source_reflow;
pub mod swarm_layout;
#[path = "text/buffer.rs"]
pub mod text_buffer;
#[path = "text/field.rs"]
pub mod text_field;
pub mod todoist;
pub mod tool_approval;
#[path = "platform/window_placement.rs"]
pub mod window_placement;

#[cfg(test)]
#[path = "search/global_tests.rs"]
mod global_search_tests;
#[path = "prompt/cache.rs"]
pub mod prompt_cache;
