mod views;

pub(crate) mod actions;
pub mod blame;
pub mod branch_detail;
mod compare;
mod config;
pub mod conflict;
pub(crate) mod detail;
pub mod dialog;
mod diff;
mod diff_preview;
mod editor_wrap;
pub mod file_history;
mod graph_preview;
mod help;
pub mod issue;
mod list;
pub(crate) mod panel_layout;
pub(crate) use panel_layout::adaptive_detail_height;
pub mod pr;
pub mod rebase;
mod refs;
pub mod tag_detail;
pub(crate) mod terminal;
pub mod uncommitted;
mod user_command;

pub use views::*;
