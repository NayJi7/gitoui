use std::rc::Rc;

use ratatui::{
    crossterm::event::KeyEvent,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
    Frame,
};

use crate::{
    app::AppContext,
    config::DetailPanel,
    event::{AppEvent, DialogKind, Sender, UserEvent, UserEventWithCount},
    git::diff::DiffEntry,
    git::{Commit, CommitHash, CommitType, FileChange, Ref, Repository},
    view::{diff::DiffView, ListRefreshViewContext, RefreshViewContext},
    widget::{
        commit_detail::{CommitDetail, CommitDetailState, DiffPreview},
        commit_list::{CommitList, CommitListState},
    },
};

/// Where a commit opened from a pull request comes from. Such a commit is
/// not part of the repository's history, so the commit graph is replaced by
/// a note saying so.
#[derive(Debug, Clone)]
pub struct PrOrigin {
    pub number: u64,
    /// `<user>:<branch>` for a fork, `<branch>` for a branch of this
    /// repository, empty when unknown.
    pub head_label: String,
}

/// Takes the place of the commit graph for a commit that comes from a pull
/// request: says where the commit is from, and that it is not in this
/// repository's history.
pub(crate) fn render_pr_origin_note(
    f: &mut Frame,
    area: Rect,
    theme: &crate::color::ColorTheme,
    origin: &PrOrigin,
) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.divider_fg))
        .style(Style::default().bg(theme.bg));
    let inner = block.inner(area);
    let label = Style::default().fg(theme.detail_label_fg);
    let pr = Style::default()
        .fg(theme.list_hash_fg)
        .add_modifier(Modifier::BOLD);
    let name = Style::default().fg(theme.list_name_fg);
    let headline = Span::styled(
        "This commit is not part of this repository's history",
        Style::default()
            .fg(theme.status_warn_fg)
            .add_modifier(Modifier::BOLD),
    );
    // With room for two lines the origin goes on its own line; the diff view
    // only leaves one, so everything then shares it.
    let two_lines = inner.height >= 2;
    let mut from = vec![Span::styled(
        if two_lines {
            "It comes from pull request "
        } else {
            ", from pull request "
        },
        label,
    )];
    from.push(Span::styled(format!("#{}", origin.number), pr));
    match origin.head_label.split_once(':') {
        Some((owner, branch)) => {
            from.push(Span::styled(", branch ", label));
            from.push(Span::styled(branch.to_string(), name));
            from.push(Span::styled(" of the fork ", label));
            from.push(Span::styled(owner.to_string(), name));
        }
        None if !origin.head_label.is_empty() => {
            from.push(Span::styled(", branch ", label));
            from.push(Span::styled(origin.head_label.clone(), name));
        }
        None => {}
    }
    from.push(Span::styled(".", label));
    let lines = if two_lines {
        vec![Line::from(headline), Line::from(from)]
    } else {
        let mut one = vec![headline];
        one.extend(from);
        vec![Line::from(one)]
    };
    f.render_widget(block, area);
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .style(Style::default().bg(theme.bg)),
        Rect::new(
            inner.x.saturating_add(1),
            inner.y,
            inner.width.saturating_sub(2),
            inner.height,
        ),
    );
}

/// The diff preview of one file: drawn by the diff page itself, so it looks
/// the same, its rows kept for the width and diff mode they were built for.
#[derive(Debug)]
enum PreviewDiff<'a> {
    Diff {
        page: Box<DiffView<'a>>,
        rows: Option<(u16, crate::config::DiffMode, Vec<Line<'static>>)>,
    },
    /// No diff to show, and why.
    Missing(String),
}

#[derive(Debug)]
pub struct DetailView<'a> {
    commit_list_state: Option<CommitListState<'a>>,
    commit_detail_state: CommitDetailState,

    commit: Commit,
    changes: Vec<FileChange>,
    refs: Vec<Ref>,
    head_branch_name: Option<String>,
    head_commit_hash: Option<CommitHash>,
    /// The pull request the user is currently exploring: named in the
    /// "Commit Details" panel title and in the note that replaces the graph.
    pr_origin: Option<PrOrigin>,

    ctx: Rc<AppContext>,
    tx: Sender,
    list_height: usize,
    /// Where the commit graph was drawn last, for the mouse.
    list_area: Option<Rect>,
    detail_area: Option<Rect>,

    /// Diffs loaded for the preview of the right half, by file path, all of
    /// the commit `preview_hash`: going back to a file does not run git again.
    preview_cache: rustc_hash::FxHashMap<String, PreviewDiff<'a>>,
    preview_hash: String,
    /// The (commit, file) previewed last: another one starts at the top.
    preview_shown: Option<(String, String)>,
    /// The mouse is over the right half: the wheel scrolls the preview.
    mouse_on_side: bool,
}

impl<'a> DetailView<'a> {
    pub fn new(
        commit_list_state: CommitListState<'a>,
        commit: Commit,
        changes: Vec<FileChange>,
        refs: Vec<Ref>,
        head_branch_name: Option<String>,
        head_commit_hash: Option<CommitHash>,
        ctx: Rc<AppContext>,
        tx: Sender,
    ) -> DetailView<'a> {
        DetailView {
            commit_list_state: Some(commit_list_state),
            commit_detail_state: CommitDetailState::default(),
            commit,
            changes,
            refs,
            head_branch_name,
            head_commit_hash,
            pr_origin: None,
            ctx,
            tx,
            list_height: 0,
            list_area: None,
            detail_area: None,
            preview_cache: Default::default(),
            preview_hash: String::new(),
            preview_shown: None,
            mouse_on_side: false,
        }
    }

    pub fn set_pr_origin(&mut self, origin: Option<PrOrigin>) {
        self.pr_origin = origin;
    }

    /// Pre-select the file whose path matches in the commit's change list.
    /// Used when arriving from Blame / FileHistory so the user lands directly
    /// on the file they were inspecting, `ensure_selected_visible` (run on
    /// the next render) scrolls the file row into view automatically. Matches
    /// against every variant of `FileChange` including the `from`/`to` sides
    /// of a Move so renames in either direction still resolve.
    pub fn select_file_by_path(&mut self, target: &str) {
        let idx = self.changes.iter().position(|c| match c {
            FileChange::Add { path, .. }
            | FileChange::Modify { path, .. }
            | FileChange::Delete { path, .. } => path == target,
            FileChange::Move { from, to, .. } => to == target || from == target,
        });
        if let Some(i) = idx {
            self.commit_detail_state.selected_file = i;
        }
    }

    pub fn handle_event(&mut self, event_with_count: UserEventWithCount, key: KeyEvent) {
        let event = event_with_count.event;
        let count = event_with_count.count;

        // Per-view shortcut: `revert` is scoped to [scope.detail] because
        // `v` is taken globally by `clean_untracked` (uncommitted view).
        // Going through the scope resolver, instead of a raw-key
        // intercept, means a user rebinding `[keybind.detail] revert`
        // works without any extra wiring, and the action panel can
        // surface the actual bound key.
        match self.ctx.keybind.resolve_scoped(&["detail"], key) {
            Some("revert") => {
                self.tx.send(AppEvent::OpenDialog(DialogKind::Revert {
                    target: self.commit.commit_hash.as_str().into(),
                }));
                return;
            }
            Some("toggle_panel") => {
                if let Some(warning) = self.ctx.toggle_detail_panel() {
                    self.tx.send(warning);
                }
                return;
            }
            _ => {}
        }

        // While the right half shows the diff, the page keys scroll it, and
        // so does the wheel when the mouse is over it.
        if self.ctx.detail_panel() == DetailPanel::Diff {
            let page = self.commit_detail_state.diff_height() as isize;
            let rows = match event {
                UserEvent::PageDown => Some(page),
                UserEvent::PageUp => Some(-page),
                UserEvent::HalfPageDown => Some(page / 2),
                UserEvent::HalfPageUp => Some(-page / 2),
                UserEvent::ScrollDown if self.mouse_on_side => Some(1),
                UserEvent::ScrollUp if self.mouse_on_side => Some(-1),
                _ => None,
            };
            if let Some(rows) = rows {
                let times = count.clamp(1, isize::MAX as usize) as isize;
                self.commit_detail_state
                    .scroll_diff(rows.saturating_mul(times));
                return;
            }
        }

        match event {
            UserEvent::NavigateDown => {
                for _ in 0..count {
                    self.commit_detail_state
                        .select_next_file(self.changes.len());
                }
            }
            UserEvent::NavigateUp => {
                for _ in 0..count {
                    self.commit_detail_state.select_prev_file();
                }
            }
            // The next keys walk through the repository's commits: a commit
            // that comes from a pull request is not among them, so they would
            // swap it for an unrelated one.
            UserEvent::NavigateRight
            | UserEvent::NavigateLeft
            | UserEvent::SelectDown
            | UserEvent::SelectUp
            | UserEvent::GoToParent
                if self.pr_origin.is_some() => {}
            UserEvent::NavigateRight => {
                self.tx.send(AppEvent::SelectOlderCommit);
            }
            UserEvent::NavigateLeft => {
                self.tx.send(AppEvent::SelectNewerCommit);
            }
            UserEvent::PageDown => {
                for _ in 0..count {
                    self.commit_detail_state.scroll_page_down();
                }
            }
            UserEvent::PageUp => {
                for _ in 0..count {
                    self.commit_detail_state.scroll_page_up();
                }
            }
            UserEvent::HalfPageDown => {
                for _ in 0..count {
                    self.commit_detail_state.scroll_half_page_down();
                }
            }
            UserEvent::HalfPageUp => {
                for _ in 0..count {
                    self.commit_detail_state.scroll_half_page_up();
                }
            }
            UserEvent::ScrollDown => {
                for _ in 0..count {
                    self.commit_detail_state.scroll_down();
                }
            }
            UserEvent::ScrollUp => {
                for _ in 0..count {
                    self.commit_detail_state.scroll_up();
                }
            }
            UserEvent::GoToTop => {
                self.commit_detail_state.select_first();
            }
            UserEvent::GoToBottom => {
                self.commit_detail_state.select_last();
            }
            UserEvent::SelectDown => {
                self.tx.send(AppEvent::SelectOlderCommit);
            }
            UserEvent::SelectUp => {
                self.tx.send(AppEvent::SelectNewerCommit);
            }
            UserEvent::GoToParent => {
                self.tx.send(AppEvent::SelectParentCommit);
            }
            UserEvent::ShortCopy => {
                self.copy_commit_hash();
            }
            UserEvent::FullCopy => {
                self.copy_commit_message();
            }
            UserEvent::UserCommand(n) => {
                self.tx.send(AppEvent::OpenUserCommand(n));
            }
            UserEvent::HelpToggle => {
                self.tx.send(AppEvent::OpenHelp);
            }
            UserEvent::Confirm => {
                self.open_selected_file_diff();
            }
            UserEvent::Blame | UserEvent::FileHistory if self.refuse_for_pr_origin() => {}
            UserEvent::Blame => {
                // Blame the currently-highlighted file in the commit's file list.
                if let Some(change) = self.changes.get(self.commit_detail_state.selected_file) {
                    let path = match change {
                        FileChange::Add { path, .. }
                        | FileChange::Modify { path, .. }
                        | FileChange::Delete { path, .. } => path.clone(),
                        FileChange::Move { to, .. } => to.clone(),
                    };
                    self.tx.send(AppEvent::OpenBlame { file_path: path });
                }
            }
            UserEvent::FileHistory => {
                if let Some(change) = self.changes.get(self.commit_detail_state.selected_file) {
                    let path = match change {
                        FileChange::Add { path, .. }
                        | FileChange::Modify { path, .. }
                        | FileChange::Delete { path, .. } => path.clone(),
                        FileChange::Move { to, .. } => to.clone(),
                    };
                    self.tx.send(AppEvent::OpenFileHistory { file_path: path });
                }
            }
            UserEvent::Cancel | UserEvent::Close => {
                self.tx.send(AppEvent::CloseDetail);
            }
            UserEvent::Refresh => {
                self.refresh();
            }
            UserEvent::AddTag => {
                self.tx.send(AppEvent::OpenDialog(DialogKind::AddTag {
                    target: self.commit.commit_hash.as_str().into(),
                }));
            }
            UserEvent::CreateBranch => {
                self.tx.send(AppEvent::OpenDialog(DialogKind::CreateBranch {
                    target: self.commit.commit_hash.as_str().into(),
                }));
            }
            UserEvent::Checkout => {
                self.tx.send(AppEvent::OpenDialog(DialogKind::Checkout {
                    target: self.commit.commit_hash.as_str().into(),
                    is_branch: false,
                }));
            }
            UserEvent::CherryPick => {
                self.tx.send(AppEvent::OpenDialog(DialogKind::CherryPick {
                    target: self.commit.commit_hash.as_str().into(),
                }));
            }
            UserEvent::Revert => {
                self.tx.send(AppEvent::OpenDialog(DialogKind::Revert {
                    target: self.commit.commit_hash.as_str().into(),
                }));
            }
            UserEvent::Drop => {
                self.tx.send(AppEvent::OpenDialog(DialogKind::Drop {
                    target: self.commit.commit_hash.as_str().into(),
                }));
            }
            UserEvent::Merge => {
                self.tx.send(AppEvent::OpenDialog(DialogKind::Merge {
                    target: self.commit.commit_hash.as_str().into(),
                    is_branch: false,
                }));
            }
            UserEvent::Rebase => {
                self.tx.send(AppEvent::OpenDialog(DialogKind::Rebase {
                    target: self.commit.commit_hash.as_str().into(),
                }));
            }
            UserEvent::Reset => {
                self.tx.send(AppEvent::OpenDialog(DialogKind::Reset {
                    target: self.commit.commit_hash.as_str().into(),
                }));
            }
            UserEvent::Squash => {
                self.tx.send(AppEvent::OpenDialog(DialogKind::Squash {
                    target: self.commit.commit_hash.as_str().into(),
                }));
            }
            UserEvent::ApplyStash => {
                self.tx.send(AppEvent::ExecuteGitAction {
                    target: self.commit.commit_hash.as_str().into(),
                    action: crate::event::GitAction::ApplyStash,
                });
            }
            UserEvent::PopStash => {
                if let Some(stash_ref) = self.stash_ref() {
                    self.tx
                        .send(AppEvent::OpenDialog(DialogKind::ConfirmPopStash {
                            stash_ref,
                        }));
                }
            }
            UserEvent::DropStash => {
                if let Some(stash_ref) = self.stash_ref() {
                    self.tx
                        .send(AppEvent::OpenDialog(DialogKind::ConfirmDropStash {
                            stash_ref,
                        }));
                }
            }
            UserEvent::CreateBranchFromStash => {
                if let Some(stash_ref) = self.stash_ref() {
                    self.tx
                        .send(AppEvent::OpenDialog(DialogKind::CreateBranchFromStash {
                            target: self.commit.commit_hash.as_str().into(),
                            stash_ref,
                        }));
                }
            }
            UserEvent::CopyStashName => {
                if let Some(stash_ref) = self.stash_ref() {
                    self.copy_to_clipboard("Stash name".into(), stash_ref);
                }
            }
            UserEvent::CopyStashHash => {
                self.copy_commit_hash();
            }
            UserEvent::AbortOperation => {
                self.tx.send(AppEvent::CheckAbortOperation);
            }
            UserEvent::AmendCommit => {
                if self.is_head_commit() {
                    self.tx.send(AppEvent::OpenDialog(DialogKind::AmendMessage {
                        current_message: self.commit.commit_message.clone(),
                    }));
                } else {
                    self.tx.send(AppEvent::NotifyWarn(
                        "Amend is only available for the HEAD commit".into(),
                    ));
                }
            }
            _ => {}
        }
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect) {
        let [list_area, detail_area] = self.split_areas(area);
        self.list_area = Some(list_area);
        self.detail_area = Some(detail_area);

        match &self.pr_origin {
            Some(origin) => render_pr_origin_note(f, list_area, &self.ctx.color_theme, origin),
            None => {
                let commit_list = CommitList::new(self.ctx.clone());
                f.render_stateful_widget(commit_list, list_area, self.as_mut_list_state());
            }
        }

        let graph_color = self
            .as_list_state()
            .graph_color_of(&self.commit.commit_hash);
        let preview_path = self.load_preview();
        // The preview rows, built by the diff page for the width of the right
        // half (less its border and padding) and the diff mode in use.
        let width = self.detail_widget().columns(detail_area)[1]
            .width
            .saturating_sub(2);
        let mode = self.ctx.diff_mode();
        if let Some(PreviewDiff::Diff { page, rows }) = preview_path
            .as_deref()
            .and_then(|path| self.preview_cache.get_mut(path))
        {
            if rows.as_ref().map(|(w, m, _)| (*w, *m)) != Some((width, mode)) {
                *rows = Some((width, mode, page.preview_lines(width)));
            }
        }
        let preview = preview_path.as_deref().and_then(|path| {
            self.preview_cache.get(path).map(|diff| DiffPreview {
                path,
                diff: match diff {
                    PreviewDiff::Diff { rows, .. } => {
                        Ok(rows.as_ref().map(|(_, _, r)| r.as_slice()).unwrap_or(&[]))
                    }
                    PreviewDiff::Missing(why) => Err(why.as_str()),
                },
            })
        });
        let commit_detail = CommitDetail::new(
            &self.commit,
            &self.changes,
            &self.refs,
            self.ctx.clone(),
            self.head_branch_name.clone(),
            self.is_head_commit(),
        )
        .with_graph_color(graph_color)
        .with_pr_origin(self.pr_origin.as_ref().map(|o| o.number))
        .with_diff_layout(self.ctx.detail_panel() == DetailPanel::Diff)
        .with_diff_preview(preview);
        f.render_stateful_widget(commit_detail, detail_area, &mut self.commit_detail_state);
    }

    pub fn update_layout(&mut self, area: Rect) {
        let [list_area, _] = self.split_areas(area);
        self.list_height = list_area.height as usize;
        // The rows under the column headers, as the list widget counts them.
        let rows = crate::widget::commit_list::commit_rows_area(list_area).height;
        self.as_mut_list_state().update_height(rows as usize);
    }

    pub fn prepare_graph_uploads(&mut self) {
        // No graph is drawn for a pull request's commit.
        if self.pr_origin.is_some() {
            return;
        }
        self.as_mut_list_state().ensure_visible_graph_uploaded();
        let ctx = self.ctx.clone();
        self.as_mut_list_state().ensure_visible_avatars_uploaded(
            &mut ctx.avatar_manager.lock().unwrap(),
            ctx.color_theme.bg,
            ctx.color_theme.list_selected_bg,
        );
    }

    pub fn clear_graph_images(&mut self) {
        self.as_mut_list_state().clear_graph_images();
    }
}

impl<'a> DetailView<'a> {
    /// Blame and the history of a file are about the repository's own files,
    /// not about a commit that comes from a pull request: say so rather than
    /// open a view of something else.
    fn refuse_for_pr_origin(&self) -> bool {
        if self.pr_origin.is_none() {
            return false;
        }
        self.tx.send(AppEvent::NotifyWarn(
            "Not available for a commit that comes from a pull request.".into(),
        ));
        true
    }

    pub fn take_list_state(&mut self) -> CommitListState<'a> {
        let mut state = self.commit_list_state.take().unwrap();
        // The view that takes the list over moves its selection from where
        // it is: the wheel may have scrolled it out of view here.
        state.reveal_selection();
        state
    }

    fn as_mut_list_state(&mut self) -> &mut CommitListState<'a> {
        self.commit_list_state.as_mut().unwrap()
    }

    pub fn as_list_state(&self) -> &CommitListState<'a> {
        self.commit_list_state.as_ref().unwrap()
    }

    pub fn drain_pending_graph_uploads(&mut self) -> Vec<String> {
        self.as_mut_list_state().drain_pending_graph_uploads()
    }

    pub fn drain_pending_avatar_deletes(&mut self) -> Vec<u16> {
        self.commit_detail_state
            .drain_pending_avatar_delete()
            .into_iter()
            .collect()
    }

    pub fn graph_image_ids_sorted(&self) -> Vec<u32> {
        self.as_list_state().graph_image_ids_sorted()
    }

    fn split_areas(&self, area: Rect) -> [Rect; 2] {
        self.ctx.split_panel_view(area)
    }

    /// Where the borders of the panel are with the sizes in use now, in the
    /// view as last drawn: keys read in one go each move them from where the
    /// one before left them.
    pub fn panel_geometry(&self) -> Option<crate::view::panel_layout::PanelGeometry> {
        let view = self.list_area?.union(self.detail_area?);
        let [_, panel] = self.split_areas(view);
        Some(crate::view::panel_layout::PanelGeometry {
            view,
            panel,
            left_width: self.detail_widget().columns(panel)[0].width,
            has_graph: true,
        })
    }

    pub fn select_older_commit(&mut self, repository: &Repository) {
        self.update_selected_commit(repository, |state| state.select_next());
    }

    pub fn select_newer_commit(&mut self, repository: &Repository) {
        self.update_selected_commit(repository, |state| state.select_prev());
    }

    pub fn select_parent_commit(&mut self, repository: &Repository) {
        self.update_selected_commit(repository, |state| state.select_parent());
    }

    /// Show the commit the list has selected (a click on the graph chose it).
    pub fn show_selected_commit(&mut self, repository: &Repository) {
        if *self.as_list_state().selected_commit_hash() == self.commit.commit_hash {
            return;
        }
        self.update_selected_commit(repository, |_| {});
    }

    fn update_selected_commit<F>(&mut self, repository: &Repository, update_commit_list_state: F)
    where
        F: FnOnce(&mut CommitListState<'a>),
    {
        let commit_list_state = self.as_mut_list_state();
        commit_list_state.reveal_selection();
        update_commit_list_state(commit_list_state);
        // Newer than the newest commit: the uncommitted changes.
        if commit_list_state.is_uncommitted_selected() {
            self.tx.send(AppEvent::OpenUncommitted);
            return;
        }
        let selected = commit_list_state.selected_commit_hash().clone();
        let (commit, changes) = repository.commit_detail(&selected);
        let refs = repository.refs(&selected).into_iter().cloned().collect();
        self.commit = commit;
        self.changes = changes;
        self.refs = refs;

        self.commit_detail_state.select_first();
    }

    fn copy_commit_hash(&self) {
        let selected = &self.commit.commit_hash;
        self.copy_to_clipboard("Commit SHA".into(), selected.as_str().into());
    }

    fn copy_commit_message(&self) {
        self.copy_to_clipboard("Commit message".into(), self.commit.commit_message.clone());
    }

    fn copy_to_clipboard(&self, name: String, value: String) {
        self.tx.send(AppEvent::CopyToClipboard { name, value });
    }

    pub fn update_color_theme(&mut self, theme: crate::color::ColorTheme) {
        std::rc::Rc::make_mut(&mut self.ctx).color_theme = theme;
    }

    pub fn refresh(&self) {
        let list_state = self.as_list_state();
        let list_context = ListRefreshViewContext::from(list_state);
        let context = RefreshViewContext::Detail { list_context };
        self.tx.send(AppEvent::Refresh(context));
    }

    /// Whether screen row `row` is in the commit graph above the panel.
    fn is_over_list(&self, row: u16) -> bool {
        self.list_area
            .is_some_and(|a| row >= a.y && row < a.y.saturating_add(a.height))
    }

    /// The wheel over the commit graph scrolls the graph, and leaves the
    /// commit shown as it is. Elsewhere it is the usual scroll event.
    pub fn handle_wheel(&mut self, _col: u16, row: u16, rows: isize) -> bool {
        if !self.is_over_list(row) {
            return false;
        }
        // A pull request's commit has a note in place of the graph: nothing
        // to scroll there, and the details below are not under the mouse.
        if self.pr_origin.is_none() {
            self.as_mut_list_state().scroll_viewport(rows);
        }
        true
    }

    /// A click on the commit graph: on a branch or a tag, its page; on a
    /// commit, that commit in this panel; on the uncommitted changes, them.
    fn handle_list_click(&mut self, col: u16, row: u16) {
        if self.pr_origin.is_some() {
            return;
        }
        let Some(list_area) = self.list_area else {
            return;
        };
        let state = self.as_list_state();
        if let Some(branch_name) = state.branch_at_position(col, row) {
            self.tx.send(AppEvent::OpenBranchDetail { branch_name });
            return;
        }
        if let Some(tag_name) = state.tag_at_position(col, row) {
            self.tx.send(AppEvent::OpenTagDetail { tag_name });
            return;
        }
        let Some(index) = state.index_at_row(list_area, row) else {
            return;
        };
        let state = self.as_mut_list_state();
        state.select(index);
        if state.is_uncommitted_selected() {
            self.tx.send(AppEvent::OpenUncommitted);
        } else {
            self.tx.send(AppEvent::ShowSelectedCommit);
        }
    }

    pub fn handle_click(&mut self, col: u16, row: u16) {
        if self.is_over_list(row) {
            self.handle_list_click(col, row);
            return;
        }
        let row = row as usize;
        let Some(detail_area) = self.detail_area else {
            return;
        };
        let detail_y = detail_area.y as usize;

        if row < detail_y {
            // Click in commit list pane, ignore
            return;
        }

        // Check if click is in action bar area (right 40%)
        let action_bar_x = self.side_x(detail_area);
        if col >= action_bar_x && self.ctx.detail_panel() == DetailPanel::Diff {
            // A click on the preview opens the full diff of that file.
            self.open_selected_file_diff();
            return;
        }
        if col >= action_bar_x {
            // The border, the title and its underline are not actions.
            let action_bar_row = (row - detail_y).checked_sub(4);
            if let Some(action_idx) = action_bar_row.and_then(|r| self.action_index_at_row(r)) {
                self.execute_action(action_idx);
            }
            return;
        }

        // Detail widget layout: separator(0) + title(1) + underline(2) + spacer(3) + content(4+)
        let detail_local_row = row - detail_y;
        if detail_local_row < 4 {
            return;
        }

        let content_row = detail_local_row - 4;
        let clicked_line = self.commit_detail_state.offset() + content_row;
        let changes_start = self.compute_changes_start_line();

        if clicked_line >= changes_start && clicked_line < changes_start + self.changes.len() {
            let file_idx = clicked_line - changes_start;
            self.commit_detail_state.selected_file = file_idx;
            self.open_selected_file_diff();
        }
    }

    pub fn handle_mouse_move(&mut self, col: u16, row: u16) {
        // Local helper: clear hover, but BEFORE clearing copy the
        // last hovered index into `selected_file` so the highlight
        // sticks where the user last pointed instead of snapping
        // back to file 0. Without this the left pane visually
        // "resets" every time the cursor leaves the file column.
        let freeze_selection = |state: &mut crate::widget::commit_detail::CommitDetailState| {
            if let Some(idx) = state.hover_file.take() {
                state.selected_file = idx;
            }
        };

        let row = row as usize;
        let Some(detail_area) = self.detail_area else {
            freeze_selection(&mut self.commit_detail_state);
            return;
        };
        let detail_y = detail_area.y as usize;
        self.mouse_on_side = row >= detail_y && col >= self.side_x(detail_area);

        // Over the graph: its branch and tag labels show they can be clicked.
        let over_list = self.is_over_list(row as u16) && self.pr_origin.is_none();
        let (branch, tag) = if over_list {
            let state = self.as_list_state();
            let branch = state.branch_at_position(col, row as u16);
            let tag = branch
                .is_none()
                .then(|| state.tag_at_position(col, row as u16))
                .flatten();
            (branch, tag)
        } else {
            (None, None)
        };
        let state = self.as_mut_list_state();
        state.set_hovered_branch(branch);
        state.set_hovered_tag(tag);

        if row < detail_y {
            freeze_selection(&mut self.commit_detail_state);
            self.commit_detail_state.hovered_action = None;
            return;
        }

        // Check if hover is in action bar area (right 40%)
        let action_bar_x = self.side_x(detail_area);
        if col >= action_bar_x {
            let action_bar_row = (row - detail_y).checked_sub(4);
            self.commit_detail_state.hovered_action =
                if self.ctx.detail_panel() == DetailPanel::Actions {
                    action_bar_row.and_then(|r| self.action_index_at_row(r))
                } else {
                    None
                };
            freeze_selection(&mut self.commit_detail_state);
            return;
        } else {
            self.commit_detail_state.hovered_action = None;
        }

        let detail_local_row = row - detail_y;
        // Detail widget layout: separator(0) + title(1) + underline(2) + spacer(3) + content(4+)
        if detail_local_row < 4 {
            freeze_selection(&mut self.commit_detail_state);
            return;
        }

        let content_row = detail_local_row - 4;
        let hover_line = self.commit_detail_state.offset() + content_row;
        let changes_start = self.compute_changes_start_line();

        if hover_line >= changes_start && hover_line < changes_start + self.changes.len() {
            self.commit_detail_state.hover_file = Some(hover_line - changes_start);
        } else {
            freeze_selection(&mut self.commit_detail_state);
        }
    }

    fn action_index_at_row(&self, action_bar_row: usize) -> Option<usize> {
        use crate::widget::commit_detail::{commit_actions, STASH_ACTIONS};
        let actions = if self.is_stash() {
            STASH_ACTIONS
        } else {
            commit_actions(self.is_head_commit())
        };
        if action_bar_row < actions.len() {
            Some(action_bar_row)
        } else {
            None
        }
    }

    fn execute_action(&self, action_idx: usize) {
        use crate::widget::commit_detail::{commit_actions, STASH_ACTIONS};
        let actions = if self.is_stash() {
            STASH_ACTIONS
        } else {
            commit_actions(self.is_head_commit())
        };
        if action_idx >= actions.len() {
            return;
        }
        let hash = self.commit.commit_hash.as_str().into();
        if self.is_stash() {
            match action_idx {
                0 => self.tx.send(AppEvent::ExecuteGitAction {
                    target: hash,
                    action: crate::event::GitAction::ApplyStash,
                }),
                1 => {
                    if let Some(stash_ref) = self.stash_ref() {
                        self.tx
                            .send(AppEvent::OpenDialog(DialogKind::ConfirmPopStash {
                                stash_ref,
                            }));
                    }
                }
                2 => {
                    if let Some(stash_ref) = self.stash_ref() {
                        self.tx
                            .send(AppEvent::OpenDialog(DialogKind::ConfirmDropStash {
                                stash_ref,
                            }));
                    }
                }
                3 => {
                    if let Some(stash_ref) = self.stash_ref() {
                        self.tx
                            .send(AppEvent::OpenDialog(DialogKind::CreateBranchFromStash {
                                target: hash,
                                stash_ref,
                            }));
                    }
                }
                4 => {
                    if let Some(stash_ref) = self.stash_ref() {
                        self.copy_to_clipboard("Stash name".into(), stash_ref);
                    }
                }
                5 => self.copy_commit_hash(),
                _ => {}
            }
        } else {
            // Indices must stay in sync with `COMMIT_ACTIONS` in
            // `src/widget/commit_detail.rs`.
            match action_idx {
                0 => self
                    .tx
                    .send(AppEvent::OpenDialog(DialogKind::AddTag { target: hash })),
                1 if self.refuse_for_pr_origin() => {}
                1 => {
                    // Blame the currently-highlighted file in the commit's
                    // change list. Same logic as the `b` keybind handler.
                    if let Some(change) = self.changes.get(self.commit_detail_state.selected_file) {
                        let path = match change {
                            FileChange::Add { path, .. }
                            | FileChange::Modify { path, .. }
                            | FileChange::Delete { path, .. } => path.clone(),
                            FileChange::Move { to, .. } => to.clone(),
                        };
                        self.tx.send(AppEvent::OpenBlame { file_path: path });
                    }
                }
                2 => self.tx.send(AppEvent::OpenDialog(DialogKind::CreateBranch {
                    target: hash,
                })),
                3 => self.tx.send(AppEvent::OpenDialog(DialogKind::Checkout {
                    target: hash,
                    is_branch: false,
                })),
                4 => self.tx.send(AppEvent::OpenDialog(DialogKind::CherryPick {
                    target: hash,
                })),
                5 => self
                    .tx
                    .send(AppEvent::OpenDialog(DialogKind::Revert { target: hash })),
                6 => self
                    .tx
                    .send(AppEvent::OpenDialog(DialogKind::Drop { target: hash })),
                7 => self.tx.send(AppEvent::OpenDialog(DialogKind::Merge {
                    target: hash,
                    is_branch: false,
                })),
                8 => self
                    .tx
                    .send(AppEvent::OpenDialog(DialogKind::Rebase { target: hash })),
                9 => self
                    .tx
                    .send(AppEvent::OpenDialog(DialogKind::Reset { target: hash })),
                10 => self
                    .tx
                    .send(AppEvent::OpenDialog(DialogKind::Squash { target: hash })),
                11 => {
                    if self.is_head_commit() {
                        self.tx.send(AppEvent::OpenDialog(DialogKind::AmendMessage {
                            current_message: self.commit.commit_message.clone(),
                        }));
                    } else {
                        self.tx.send(AppEvent::NotifyWarn(
                            "Amend is only available for the HEAD commit".into(),
                        ));
                    }
                }
                _ => {}
            }
        }
    }

    fn is_head_commit(&self) -> bool {
        if let Some(ref head_hash) = self.head_commit_hash {
            return *head_hash == self.commit.commit_hash;
        }
        // Fallback: check if any branch ref on this commit matches head_branch_name
        if let Some(ref head_name) = self.head_branch_name {
            return self.refs.iter().any(|r| {
                if let Ref::Branch { name, .. } = r {
                    name == head_name
                } else {
                    false
                }
            });
        }
        false
    }

    fn is_stash(&self) -> bool {
        matches!(self.commit.commit_type, CommitType::Stash)
    }

    fn stash_ref(&self) -> Option<String> {
        self.refs.iter().find_map(|r| {
            if let Ref::Stash { name, .. } = r {
                Some(name.clone())
            } else {
                None
            }
        })
    }

    /// The path of the file the panel highlights: under the mouse, or else
    /// the selected one. For a rename, its new path.
    fn highlighted_path(&self) -> Option<String> {
        let state = &self.commit_detail_state;
        let idx = state.hover_file.unwrap_or(state.selected_file);
        self.changes.get(idx).map(|change| match change {
            FileChange::Add { path, .. }
            | FileChange::Modify { path, .. }
            | FileChange::Delete { path, .. } => path.clone(),
            FileChange::Move { to, .. } => to.clone(),
        })
    }

    /// Load the diff the right half previews, when it shows one, and return
    /// the path of its file. The diff of each file is loaded once per commit.
    fn load_preview(&mut self) -> Option<String> {
        if self.ctx.detail_panel() != DetailPanel::Diff {
            return None;
        }
        let hash = self.commit.commit_hash.as_str().to_string();
        let path = self.highlighted_path()?;
        if self.preview_hash != hash {
            self.preview_cache.clear();
            self.preview_hash = hash.clone();
        }
        if !self.preview_cache.contains_key(&path) {
            let diff = if crate::git::diff::is_binary_extension(&path) {
                PreviewDiff::Missing("Binary file: no diff to show".to_string())
            } else {
                match DiffEntry::load_for_file(&self.ctx.repo_path, &hash, &path) {
                    Ok(entry) => PreviewDiff::Diff {
                        page: Box::new(DiffView::new(
                            None,
                            vec![entry],
                            self.ctx.clone(),
                            self.tx.clone(),
                            format!("Diff: {path}"),
                            hash.clone(),
                            Vec::new(),
                            self.ctx.repo_path.clone(),
                        )),
                        rows: None,
                    },
                    Err(_) => PreviewDiff::Missing("No changes to show".to_string()),
                }
            };
            self.preview_cache.insert(path.clone(), diff);
        }
        let shown = Some((hash, path.clone()));
        if self.preview_shown != shown {
            self.preview_shown = shown;
            self.commit_detail_state.reset_diff_scroll();
        }
        Some(path)
    }

    fn open_selected_file_diff(&self) {
        if let Some(change) = self.changes.get(self.commit_detail_state.selected_file) {
            match change {
                FileChange::Add { path, .. } | FileChange::Modify { path, .. } => {
                    self.tx.send(AppEvent::OpenFileDiff {
                        hash: self.commit.commit_hash.as_str().to_string(),
                        file_path: path.clone(),
                    });
                }
                FileChange::Move { to, .. } => {
                    self.tx.send(AppEvent::OpenFileDiff {
                        hash: self.commit.commit_hash.as_str().to_string(),
                        file_path: to.clone(),
                    });
                }
                FileChange::Delete { path, .. } => {
                    self.tx.send(AppEvent::OpenFileDiff {
                        hash: self.commit.commit_hash.as_str().to_string(),
                        file_path: path.clone(),
                    });
                }
            }
        }
    }

    /// The panel widget for the mouse maths, laid out like the one drawn.
    fn detail_widget(&self) -> CommitDetail<'_> {
        CommitDetail::new(
            &self.commit,
            &self.changes,
            &self.refs,
            self.ctx.clone(),
            self.head_branch_name.clone(),
            self.is_head_commit(),
        )
        .with_diff_layout(self.ctx.detail_panel() == DetailPanel::Diff)
    }

    /// First column of the right half (diff or git actions).
    fn side_x(&self, detail_area: Rect) -> u16 {
        self.detail_widget().columns(detail_area)[1].x
    }

    /// The row of the commit panel where the list of changed files starts.
    /// It is the widget itself that says so: wrapped values move it with the
    /// width of the panel.
    fn compute_changes_start_line(&self) -> usize {
        let Some(area) = self.detail_area else {
            return 0;
        };
        self.detail_widget().changes_start_in(area)
    }
}
