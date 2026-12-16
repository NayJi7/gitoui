//! The diff of the selected file in the right half of the panel under the
//! graph, shared by the commit details and the uncommitted changes: each
//! file's diff is loaded once, drawn by the diff page itself so it looks the
//! same, its rows kept for the width and diff mode they were built for.

use std::rc::Rc;

use ratatui::text::Line;
use rustc_hash::FxHashMap;

use crate::{
    app::AppContext, config::DiffMode, event::Sender, git::diff::DiffEntry, view::diff::DiffView,
    widget::commit_detail::DiffPreview,
};

/// The diff preview of one file.
#[derive(Debug)]
pub enum PreviewDiff<'a> {
    Diff {
        page: Box<DiffView<'a>>,
        rows: Option<(u16, DiffMode, Vec<Line<'static>>)>,
    },
    /// No diff to show, and why.
    Missing(String),
}

impl<'a> PreviewDiff<'a> {
    /// The preview of `entry`, loaded for the file at `path`; `hash` is the
    /// commit it belongs to (empty for the uncommitted changes).
    pub fn of_entry(
        entry: DiffEntry,
        path: &str,
        hash: &str,
        ctx: &Rc<AppContext>,
        tx: &Sender,
    ) -> Self {
        PreviewDiff::Diff {
            page: Box::new(DiffView::new(
                None,
                vec![entry],
                ctx.clone(),
                tx.clone(),
                format!("Diff: {path}"),
                hash.to_string(),
                Vec::new(),
                ctx.repo_path.clone(),
            )),
            rows: None,
        }
    }
}

/// The previews loaded for one commit (or for the uncommitted changes as
/// they are now), by file path.
#[derive(Debug, Default)]
pub struct PreviewCache<'a> {
    /// What the previews belong to: another commit, or the uncommitted
    /// changes reloaded, empties the cache.
    owner: String,
    diffs: FxHashMap<String, PreviewDiff<'a>>,
    /// The (owner, file) previewed last: another one starts at the top.
    shown: Option<(String, String)>,
}

impl<'a> PreviewCache<'a> {
    /// Loads the preview of `path`, owned by `owner`, with `load` the first
    /// time. Returns true when it is another file than the one shown last,
    /// whose scroll starts over.
    pub fn load(
        &mut self,
        owner: &str,
        path: &str,
        load: impl FnOnce() -> PreviewDiff<'a>,
    ) -> bool {
        if self.owner != owner {
            self.diffs.clear();
            self.owner = owner.to_string();
        }
        if !self.diffs.contains_key(path) {
            let diff = if crate::git::diff::is_binary_extension(path) {
                PreviewDiff::Missing("Binary file: no diff to show".to_string())
            } else {
                load()
            };
            self.diffs.insert(path.to_string(), diff);
        }
        let shown = Some((owner.to_string(), path.to_string()));
        if self.shown != shown {
            self.shown = shown;
            return true;
        }
        false
    }

    /// Forgets every preview: the files they show changed.
    pub fn clear(&mut self) {
        self.diffs.clear();
        self.shown = None;
    }

    /// The preview of `path`, its rows built for a right half `width` cells
    /// wide (less its border and padding) and the diff mode `mode`.
    pub fn preview<'s>(
        &'s mut self,
        path: &'s str,
        width: u16,
        mode: DiffMode,
    ) -> Option<DiffPreview<'s>> {
        if let Some(PreviewDiff::Diff { page, rows }) = self.diffs.get_mut(path) {
            if rows.as_ref().map(|(w, m, _)| (*w, *m)) != Some((width, mode)) {
                *rows = Some((width, mode, page.preview_lines(width)));
            }
        }
        self.diffs.get(path).map(|diff| DiffPreview {
            path,
            diff: match diff {
                PreviewDiff::Diff { rows, .. } => {
                    Ok(rows.as_ref().map(|(_, _, r)| r.as_slice()).unwrap_or(&[]))
                }
                PreviewDiff::Missing(why) => Err(why.as_str()),
            },
        })
    }
}
