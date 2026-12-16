use std::rc::Rc;

use ratatui::{crossterm::event::KeyEvent, layout::Rect, Frame};

use crate::{
    app::AppContext,
    config::DetailPanel,
    event::{AppEvent, DialogKind, Sender, UserEvent, UserEventWithCount},
    git::{diff::DiffEntry, status::StatusType},
    view::diff_preview::{PreviewCache, PreviewDiff},
    widget::commit_list::{CommitList, CommitListState},
    widget::uncommitted::{
        UncommittedFile, UncommittedSection, UncommittedState, UncommittedWidget,
    },
};

#[derive(Debug)]
pub struct UncommittedView<'a> {
    commit_list_state: Option<CommitListState<'a>>,
    ctx: Rc<AppContext>,
    tx: Sender,
    pub unstaged: Vec<UncommittedFile>,
    pub staged: Vec<UncommittedFile>,
    pub untracked: Vec<UncommittedFile>,
    state: UncommittedState,
    /// Where the commit graph was drawn last, for the mouse.
    list_area: Option<Rect>,
    detail_area: Option<Rect>,
    /// Diffs loaded for the preview of the right half, like in a commit's
    /// details; emptied when the file lists are reloaded.
    preview_cache: PreviewCache<'a>,
    /// The mouse is over the right half: the wheel scrolls the preview.
    mouse_on_side: bool,
}

/// What the preview cache of the uncommitted changes belongs to.
const PREVIEW_OWNER: &str = "uncommitted";

impl<'a> UncommittedView<'a> {
    pub fn new(
        unstaged: Vec<UncommittedFile>,
        staged: Vec<UncommittedFile>,
        untracked: Vec<UncommittedFile>,
        commit_list_state: Option<CommitListState<'a>>,
        ctx: Rc<AppContext>,
        tx: Sender,
    ) -> Self {
        let mut state = UncommittedState::default();
        // Select the first available file by default (Staged -> Unstaged -> Untracked)
        if !staged.is_empty() {
            state.section = UncommittedSection::Staged;
            state.selected = 0;
        } else if !unstaged.is_empty() {
            state.section = UncommittedSection::Unstaged;
            state.selected = 0;
        } else if !untracked.is_empty() {
            state.section = UncommittedSection::Untracked;
            state.selected = 0;
        }
        Self {
            commit_list_state,
            ctx,
            tx,
            unstaged,
            staged,
            untracked,
            state,
            list_area: None,
            detail_area: None,
            preview_cache: Default::default(),
            mouse_on_side: false,
        }
    }

    /// The file lists were reloaded: the previews may show stale diffs.
    pub fn files_changed(&mut self) {
        self.preview_cache.clear();
    }

    pub fn handle_event(&mut self, event_with_count: UserEventWithCount, key_event: KeyEvent) {
        let event = event_with_count.event;
        let count = event_with_count.count;

        // The right half switches between the diff and the git actions with
        // the same key as in a commit's details.
        if self.ctx.keybind.resolve_scoped(&["detail"], key_event) == Some("toggle_panel") {
            if let Some(warning) = self.ctx.toggle_detail_panel() {
                self.tx.send(warning);
            }
            return;
        }

        // While the right half shows the diff, the page keys scroll it, and
        // so does the wheel when the mouse is over it.
        if self.ctx.detail_panel() == DetailPanel::Diff {
            let page = self.state.preview.height() as isize;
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
                self.state.preview.scroll_by(rows.saturating_mul(times));
                return;
            }
        }

        match event {
            UserEvent::NavigateDown => {
                for _ in 0..count {
                    self.state.select_next_global(
                        self.staged.len(),
                        self.unstaged.len(),
                        self.untracked.len(),
                    );
                }
            }
            UserEvent::NavigateUp => {
                for _ in 0..count {
                    self.state.select_prev_global(
                        self.staged.len(),
                        self.unstaged.len(),
                        self.untracked.len(),
                    );
                }
            }
            UserEvent::ScrollDown => {
                for _ in 0..count {
                    self.state.scroll_down();
                }
            }
            UserEvent::ScrollUp => {
                for _ in 0..count {
                    self.state.scroll_up();
                }
            }
            // Like in a commit's details, the next keys walk through the
            // commits: the uncommitted changes are the newest row, so only
            // the older direction goes anywhere, to the commit below.
            UserEvent::NavigateRight | UserEvent::SelectDown => {
                if let Some(state) = self.commit_list_state.as_mut() {
                    state.reveal_selection();
                    for _ in 0..count.max(1) {
                        state.select_next();
                    }
                    if !state.is_uncommitted_selected() {
                        self.tx.send(AppEvent::OpenDetail);
                    }
                }
            }
            UserEvent::NavigateLeft | UserEvent::SelectUp => {}
            UserEvent::Stage => {
                if matches!(
                    self.state.section,
                    UncommittedSection::Unstaged | UncommittedSection::Untracked
                ) {
                    if let Some(file) =
                        self.state
                            .selected_file(&self.unstaged, &self.staged, &self.untracked)
                    {
                        self.tx.send(AppEvent::StageFile {
                            file: file.path.clone(),
                        });
                    }
                }
            }
            UserEvent::StageAll if (!self.unstaged.is_empty() || !self.untracked.is_empty()) => {
                self.tx
                    .send(AppEvent::OpenDialog(DialogKind::ConfirmStageAll));
            }
            UserEvent::Unstage if self.state.section == UncommittedSection::Staged => {
                if let Some(file) =
                    self.state
                        .selected_file(&self.unstaged, &self.staged, &self.untracked)
                {
                    self.tx.send(AppEvent::UnstageFile {
                        file: file.path.clone(),
                    });
                }
            }
            UserEvent::UnstageAll | UserEvent::Pull if !self.staged.is_empty() => {
                self.tx
                    .send(AppEvent::OpenDialog(DialogKind::ConfirmUnstageAll));
            }
            UserEvent::Discard => {
                if let Some(file) =
                    self.state
                        .selected_file(&self.unstaged, &self.staged, &self.untracked)
                {
                    self.tx
                        .send(AppEvent::OpenDialog(DialogKind::ConfirmDiscardFile {
                            file: file.path.clone(),
                        }));
                }
            }
            UserEvent::DiscardAll if (!self.unstaged.is_empty() || !self.staged.is_empty()) => {
                self.tx
                    .send(AppEvent::OpenDialog(DialogKind::ConfirmDiscardAll));
            }
            UserEvent::Stash | UserEvent::Reset => {
                self.tx
                    .send(AppEvent::OpenDialog(DialogKind::StashWithMessage));
            }
            UserEvent::Commit => {
                self.tx
                    .send(AppEvent::OpenDialog(DialogKind::CommitWithMessage));
            }
            UserEvent::CleanUntracked => {
                self.tx
                    .send(AppEvent::OpenDialog(DialogKind::CleanUntracked));
            }
            UserEvent::Confirm => {
                self.open_selected_file();
            }
            UserEvent::Cancel | UserEvent::Close => {
                self.tx.send(AppEvent::CloseDetail);
            }
            UserEvent::Refresh => {
                self.refresh();
            }
            UserEvent::Blame => {
                // Open blame for the currently-selected file in any of the
                // three lists. Skip deleted files (nothing to blame on disk).
                if let Some(file) =
                    self.state
                        .selected_file(&self.unstaged, &self.staged, &self.untracked)
                {
                    if file.status != StatusType::Deleted {
                        self.tx.send(AppEvent::OpenBlame {
                            file_path: file.path.clone(),
                        });
                    }
                }
            }
            UserEvent::FileHistory => {
                if let Some(file) =
                    self.state
                        .selected_file(&self.unstaged, &self.staged, &self.untracked)
                {
                    self.tx.send(AppEvent::OpenFileHistory {
                        file_path: file.path.clone(),
                    });
                }
            }
            _ => {}
        }
    }

    /// The graph above (none without a commit list) and the panel below.
    fn split_areas(&self, area: Rect) -> [Rect; 2] {
        if self.commit_list_state.is_some() {
            self.ctx.split_panel_view(area)
        } else {
            [Rect::new(area.x, area.y, area.width, 0), area]
        }
    }

    /// The file list and the right half (diff or git actions), as last drawn.
    fn panel_columns(&self) -> Option<[Rect; 2]> {
        Some(self.panel_widget().columns(self.detail_area?))
    }

    /// The panel widget for the mouse maths, laid out like the one drawn.
    fn panel_widget(&self) -> UncommittedWidget<'_> {
        UncommittedWidget::new(
            &self.unstaged,
            &self.staged,
            &self.untracked,
            self.ctx.clone(),
        )
        .with_diff_layout(self.ctx.detail_panel() == DetailPanel::Diff)
    }

    /// Opens the selected file: its diff, or the resolve editor for a
    /// conflict.
    fn open_selected_file(&self) {
        let Some(file) = self
            .state
            .selected_file(&self.unstaged, &self.staged, &self.untracked)
        else {
            return;
        };
        if file.status == StatusType::Unmerged {
            // Enter (or click) on a conflicted file opens the three-way
            // resolve editor directly, no dedicated key, the default action
            // does the right thing.
            self.tx.send(AppEvent::OpenConflictEditor {
                file_path: file.path.clone(),
            });
        } else if file.status == StatusType::Deleted {
            self.tx.send(AppEvent::NotifyWarn(
                "Cannot view diff for a deleted file.".to_string(),
            ));
        } else {
            self.tx.send(AppEvent::OpenUncommittedDiff {
                file_path: file.path.clone(),
                is_staged: self.state.section == UncommittedSection::Staged,
            });
        }
    }

    /// Load the diff the right half previews, when it shows one, and return
    /// the path of its file: the diff the full page shows (staged and
    /// unstaged hunks together, an untracked file as all additions).
    fn load_preview(&mut self) -> Option<String> {
        if self.ctx.detail_panel() != DetailPanel::Diff {
            return None;
        }
        let file = self
            .state
            .selected_file(&self.unstaged, &self.staged, &self.untracked)?;
        let path = file.path.clone();
        let status = file.status.clone();
        let untracked = self.state.section == UncommittedSection::Untracked;
        let (ctx, tx) = (&self.ctx, &self.tx);
        let other_file = self.preview_cache.load(PREVIEW_OWNER, &path, || {
            if status == StatusType::Unmerged {
                return PreviewDiff::Missing("Conflict: ↵ opens the resolve editor".to_string());
            }
            let entry = if untracked {
                DiffEntry::load_untracked_file(&ctx.repo_path, &path).map(Some)
            } else {
                DiffEntry::load_combined_uncommitted_for_file(&ctx.repo_path, &path, 3)
                    .map_err(|e| e.to_string())
            };
            match entry {
                Ok(Some(entry)) => PreviewDiff::of_entry(entry, &path, "", ctx, tx),
                Err(e) if e == "binary" => {
                    PreviewDiff::Missing("Binary file: no diff to show".to_string())
                }
                _ => PreviewDiff::Missing("No changes to show".to_string()),
            }
        });
        if other_file {
            self.state.preview.reset();
        }
        Some(path)
    }

    /// Where the borders of the panel are with the sizes in use now, in the
    /// view as last drawn: keys read in one go each move them from where the
    /// one before left them.
    pub fn panel_geometry(&self) -> Option<crate::view::panel_layout::PanelGeometry> {
        let drawn = self.detail_area?;
        let view = self.list_area.map_or(drawn, |list| list.union(drawn));
        let [_, panel] = self.split_areas(view);
        let [files, _] = self.panel_widget().columns(panel);
        Some(crate::view::panel_layout::PanelGeometry {
            view,
            panel,
            left_width: files.width,
            has_graph: self.list_area.is_some(),
        })
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect) {
        let [list_area, detail_area] = self.split_areas(area);

        if let Some(ref mut list_state) = self.commit_list_state {
            let commit_list = CommitList::new(self.ctx.clone());
            f.render_stateful_widget(commit_list, list_area, list_state);
            self.list_area = Some(list_area);
        } else {
            self.list_area = None;
        }

        let preview_path = self.load_preview();
        // The preview rows, built by the diff page for the width of the right
        // half (less its border and padding) and the diff mode in use.
        let width = self.panel_widget().columns(detail_area)[1]
            .width
            .saturating_sub(2);
        let mode = self.ctx.diff_mode();
        let preview = preview_path
            .as_deref()
            .and_then(|path| self.preview_cache.preview(path, width, mode));
        let widget = UncommittedWidget::new(
            &self.unstaged,
            &self.staged,
            &self.untracked,
            self.ctx.clone(),
        )
        .with_diff_layout(self.ctx.detail_panel() == DetailPanel::Diff)
        .with_diff_preview(preview);
        f.render_stateful_widget(widget, detail_area, &mut self.state);
        self.detail_area = Some(detail_area);
    }

    pub fn update_layout(&mut self, area: Rect) {
        let [list_area, _] = self.split_areas(area);
        if let Some(ref mut list_state) = self.commit_list_state {
            // The rows under the column headers, as the list widget counts them.
            let rows = crate::widget::commit_list::commit_rows_area(list_area).height;
            list_state.update_height(rows as usize);
        }
    }

    pub fn handle_click(&mut self, col: u16, row: u16) {
        if self.is_over_list(row) {
            self.handle_list_click(col, row);
            return;
        }
        if let (Some(detail_area), Some([files_area, actions_area])) =
            (self.detail_area, self.panel_columns())
        {
            if col >= actions_area.x
                && row >= detail_area.y
                && self.ctx.detail_panel() == DetailPanel::Diff
            {
                // A click on the preview opens the full diff of that file.
                self.open_selected_file();
                return;
            }
            if col >= actions_area.x && row >= detail_area.y {
                // The border, the title and its underline are not actions.
                let action_bar_row = (row - detail_area.y)
                    .checked_sub(4)
                    .map_or(usize::MAX, usize::from);
                if action_bar_row == 0 {
                    self.tx
                        .send(AppEvent::OpenDialog(DialogKind::StashWithMessage));
                } else if action_bar_row == 1 {
                    self.tx
                        .send(AppEvent::OpenDialog(DialogKind::CommitWithMessage));
                } else if action_bar_row == 2 {
                    self.tx
                        .send(AppEvent::OpenDialog(DialogKind::CleanUntracked));
                } else if action_bar_row == 3 {
                    // Blame the file currently selected in the left-hand list.
                    if let Some(file) =
                        self.state
                            .selected_file(&self.unstaged, &self.staged, &self.untracked)
                    {
                        if file.status != StatusType::Deleted {
                            self.tx.send(AppEvent::OpenBlame {
                                file_path: file.path.clone(),
                            });
                        }
                    }
                }
                return;
            }

            let mut clicked_on_file = false;
            if col >= detail_area.x && col < files_area.right() && row >= detail_area.y {
                // Widget layout: separator(0) + title(1) + underline(2) + spacer(3) + [banner?] + content
                let banner_offset = crate::widget::uncommitted::banner_rows(
                    files_area.width,
                    self.conflict_count(),
                ) as u16;
                // Above the files (title, banner) is not a file.
                let visible_row = row
                    .checked_sub(detail_area.y + 4 + banner_offset)
                    .map_or(usize::MAX, usize::from);

                // Content layout: each section takes N lines (N=1 if empty, N=len if files)
                // Separators between sections add 1 line each
                let staged_rows = if self.staged.is_empty() {
                    1
                } else {
                    self.staged.len()
                };
                let unstaged_rows = if self.unstaged.is_empty() {
                    1
                } else {
                    self.unstaged.len()
                };
                let untracked_rows = if self.untracked.is_empty() {
                    1
                } else {
                    self.untracked.len()
                };
                let total_lines = staged_rows + 1 + unstaged_rows + 1 + untracked_rows;

                // Ignore clicks outside the visible content area or beyond total data
                if visible_row < self.state.height {
                    let local_row = visible_row + self.state.offset;
                    if local_row < total_lines {
                        let unstaged_start = staged_rows + 1; // +1 separator
                        let untracked_start = unstaged_start + unstaged_rows + 1; // +1 separator

                        // Files start at section start (title row = first file row)
                        if local_row < staged_rows && !self.staged.is_empty() {
                            self.state.section = UncommittedSection::Staged;
                            self.state.selected = local_row;
                            clicked_on_file = true;
                        } else if local_row >= unstaged_start
                            && local_row < unstaged_start + unstaged_rows
                            && !self.unstaged.is_empty()
                        {
                            self.state.section = UncommittedSection::Unstaged;
                            self.state.selected = local_row - unstaged_start;
                            clicked_on_file = true;
                        } else if local_row >= untracked_start
                            && local_row < untracked_start + untracked_rows
                            && !self.untracked.is_empty()
                        {
                            self.state.section = UncommittedSection::Untracked;
                            self.state.selected = local_row - untracked_start;
                            clicked_on_file = true;
                        }
                    }
                }
            }

            // Open diff only when clicking directly on a file
            if clicked_on_file {
                self.open_selected_file();
            }
        }
    }

    pub fn handle_mouse_move(&mut self, col: u16, row: u16) {
        self.hover_list(col, row);
        // Over the graph the hover changes nothing else: the selected
        // commit stays the uncommitted changes shown below.
        if let Some(detail_area) = self.detail_area {
            if row < detail_area.y {
                return;
            }
        } else {
            return;
        }

        if let (Some(detail_area), Some([files_area, actions_area])) =
            (self.detail_area, self.panel_columns())
        {
            self.mouse_on_side = col >= actions_area.x && row >= detail_area.y;
            if self.mouse_on_side && self.ctx.detail_panel() == DetailPanel::Diff {
                self.state.hovered_action = None;
                return;
            }
            // Action bar hover (right side)
            if col >= actions_area.x && row >= detail_area.y {
                // The border, the title and its underline are not actions.
                let action_bar_row = (row - detail_area.y)
                    .checked_sub(4)
                    .map_or(usize::MAX, usize::from);
                self.state.hovered_action = if action_bar_row < 4 {
                    Some(action_bar_row)
                } else {
                    None
                };
                return;
            }

            // Files area hover (left side)
            if col >= detail_area.x && col < files_area.right() && row >= detail_area.y {
                // Widget layout: separator(0) + title(1) + underline(2) + spacer(3) + [banner?] + content
                let banner_offset = crate::widget::uncommitted::banner_rows(
                    files_area.width,
                    self.conflict_count(),
                ) as u16;
                let scroll_start = detail_area.y + 4 + banner_offset;
                let visible_row = row
                    .checked_sub(scroll_start)
                    .map_or(usize::MAX, usize::from);

                // Content layout: each section takes N lines (N=1 if empty, N=len if files)
                // Separators between sections add 1 line each
                let staged_rows = if self.staged.is_empty() {
                    1
                } else {
                    self.staged.len()
                };
                let unstaged_rows = if self.unstaged.is_empty() {
                    1
                } else {
                    self.unstaged.len()
                };
                let untracked_rows = if self.untracked.is_empty() {
                    1
                } else {
                    self.untracked.len()
                };
                let total_lines = staged_rows + 1 + unstaged_rows + 1 + untracked_rows;

                // Only update selection if mouse is inside visible content and within data bounds
                if visible_row < self.state.height {
                    let local_row = visible_row + self.state.offset;
                    if local_row < total_lines {
                        let unstaged_start = staged_rows + 1; // +1 separator
                        let untracked_start = unstaged_start + unstaged_rows + 1; // +1 separator

                        // Files start at section start (title row = first file row)
                        if local_row < staged_rows && !self.staged.is_empty() {
                            self.state.section = UncommittedSection::Staged;
                            self.state.selected = local_row;
                        } else if local_row >= unstaged_start
                            && local_row < unstaged_start + unstaged_rows
                            && !self.unstaged.is_empty()
                        {
                            self.state.section = UncommittedSection::Unstaged;
                            self.state.selected = local_row - unstaged_start;
                        } else if local_row >= untracked_start
                            && local_row < untracked_start + untracked_rows
                            && !self.untracked.is_empty()
                        {
                            self.state.section = UncommittedSection::Untracked;
                            self.state.selected = local_row - untracked_start;
                        }
                    }
                }
            } else {
                self.state.hovered_action = None;
            }
        }
    }

    pub fn take_list_state(&mut self) -> Option<CommitListState<'a>> {
        let mut state = self.commit_list_state.take()?;
        // The view that takes the list over moves its selection from where
        // it is: the wheel may have scrolled it out of view here.
        state.reveal_selection();
        Some(state)
    }

    /// Whether screen row `row` is in the commit graph above the panel.
    fn is_over_list(&self, row: u16) -> bool {
        self.list_area
            .is_some_and(|a| row >= a.y && row < a.y.saturating_add(a.height))
    }

    /// The wheel over the commit graph scrolls the graph, and leaves the
    /// uncommitted changes shown. Elsewhere it is the usual scroll event.
    pub fn handle_wheel(&mut self, _col: u16, row: u16, rows: isize) -> bool {
        if !self.is_over_list(row) {
            return false;
        }
        if let Some(state) = self.commit_list_state.as_mut() {
            state.scroll_viewport(rows);
        }
        true
    }

    /// A click on the commit graph: on a branch or a tag, its page; on a
    /// commit, its detail. The uncommitted changes are already shown here.
    fn handle_list_click(&mut self, col: u16, row: u16) {
        let (Some(list_area), Some(state)) = (self.list_area, self.commit_list_state.as_mut())
        else {
            return;
        };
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
        state.select(index);
        if !state.is_uncommitted_selected() {
            self.tx.send(AppEvent::OpenDetail);
        }
    }

    /// The mouse over the graph: its branch and tag labels show they can be
    /// clicked.
    fn hover_list(&mut self, col: u16, row: u16) {
        let over = self.is_over_list(row);
        let Some(state) = self.commit_list_state.as_mut() else {
            return;
        };
        let branch = over.then(|| state.branch_at_position(col, row)).flatten();
        let tag = (over && branch.is_none())
            .then(|| state.tag_at_position(col, row))
            .flatten();
        state.set_hovered_branch(branch);
        state.set_hovered_tag(tag);
    }

    pub fn selected_path(&self) -> Option<&str> {
        self.state
            .selected_file(&self.unstaged, &self.staged, &self.untracked)
            .map(|f| f.path.as_str())
    }

    /// Returns true when an unmerged file is present, must mirror the
    /// banner-rendering condition in `widget/uncommitted.rs` so click/hover
    /// row maths stay aligned with what the user sees.
    fn conflict_count(&self) -> usize {
        self.unstaged
            .iter()
            .filter(|f| f.status == StatusType::Unmerged)
            .count()
    }

    pub fn section(&self) -> UncommittedSection {
        self.state.section
    }

    pub fn reselect(&mut self, path: &str) {
        if let Some(idx) = self.staged.iter().position(|f| f.path == path) {
            self.state.section = UncommittedSection::Staged;
            self.state.selected = idx;
        } else if let Some(idx) = self.unstaged.iter().position(|f| f.path == path) {
            self.state.section = UncommittedSection::Unstaged;
            self.state.selected = idx;
        } else if let Some(idx) = self.untracked.iter().position(|f| f.path == path) {
            self.state.section = UncommittedSection::Untracked;
            self.state.selected = idx;
        } else {
            let files: &[UncommittedFile] = match self.state.section {
                UncommittedSection::Staged => &self.staged,
                UncommittedSection::Unstaged => &self.unstaged,
                UncommittedSection::Untracked => &self.untracked,
            };
            self.state.selected = self.state.selected.min(files.len().saturating_sub(1));
        }
    }

    pub fn update_color_theme(&mut self, theme: crate::color::ColorTheme) {
        std::rc::Rc::make_mut(&mut self.ctx).color_theme = theme;
    }

    pub fn refresh(&self) {
        self.tx.send(AppEvent::RefreshUncommitted);
    }

    pub fn prepare_graph_uploads(&mut self) {
        if let Some(ref mut list_state) = self.commit_list_state {
            list_state.ensure_visible_graph_uploaded();
            list_state.ensure_visible_avatars_uploaded(
                &mut self.ctx.avatar_manager.lock().unwrap(),
                self.ctx.color_theme.bg,
                self.ctx.color_theme.list_selected_bg,
            );
        }
    }

    pub fn clear_graph_images(&mut self) {
        if let Some(ref mut list_state) = self.commit_list_state {
            list_state.clear_graph_images();
        }
    }

    pub fn drain_pending_graph_uploads(&mut self) -> Vec<String> {
        if let Some(ref mut list_state) = self.commit_list_state {
            list_state.drain_pending_graph_uploads()
        } else {
            Vec::new()
        }
    }

    pub fn graph_image_ids_sorted(&self) -> Vec<u32> {
        if let Some(ref list_state) = self.commit_list_state {
            list_state.graph_image_ids_sorted()
        } else {
            Vec::new()
        }
    }

    pub fn footer_hint(&self) -> String {
        let has_conflicts = self
            .unstaged
            .iter()
            .any(|f| f.status == StatusType::Unmerged);
        let has_unstaged = !self.unstaged.is_empty() || !self.untracked.is_empty();
        let has_staged = !self.staged.is_empty();
        let can_unstage = has_staged;
        let can_discard = has_unstaged || has_staged;
        let kb = &self.ctx.keybind;
        let global = |event: crate::event::UserEvent, label: &str| -> String {
            let k = kb.primary_global_key(event);
            if k.is_empty() {
                label.to_string()
            } else {
                format!("{k}:{label}")
            }
        };
        let mut parts = Vec::new();
        let toggle = kb.primary_scoped_key(&["detail"], "toggle_panel");
        if !toggle.is_empty() {
            parts.push(match self.ctx.detail_panel() {
                DetailPanel::Diff => format!("{toggle}:actions"),
                DetailPanel::Actions => format!("{toggle}:diff"),
            });
        }
        if has_conflicts {
            parts.push(global(crate::event::UserEvent::Stage, "resolve"));
        } else if has_unstaged {
            parts.push(global(crate::event::UserEvent::Stage, "stage"));
            parts.push(global(crate::event::UserEvent::StageAll, "stage-all"));
        }
        if can_unstage {
            parts.push(global(crate::event::UserEvent::Unstage, "unstage"));
            if has_staged {
                // `unstage_all` shares the `U` key with `pull` via the
                // view's event-merge, surface the canonical Pull key
                // so footer + behaviour stay consistent.
                parts.push(global(crate::event::UserEvent::Pull, "unstage-all"));
            }
        }
        if can_discard {
            parts.push(global(crate::event::UserEvent::Discard, "discard"));
            if has_unstaged || has_staged {
                parts.push(global(crate::event::UserEvent::DiscardAll, "discard-all"));
            }
        }
        // commit (w), stash (i) and clean-untracked (v) are deliberately
        // omitted here, they all live in the right-hand "Git Actions" panel
        // (see `widget/uncommitted.rs::render_action_bar`). Repeating them
        // here would just clutter the bottom strip.
        if !self.unstaged.is_empty() || !self.staged.is_empty() || !self.untracked.is_empty() {
            parts.push(global(crate::event::UserEvent::FileHistory, "history"));
        }
        parts.push(global(crate::event::UserEvent::Refresh, "fetch"));
        if let Some(hint) = crate::view::panel_layout::resize_hint(kb) {
            parts.push(hint.to_string());
        }
        format!("⌘ {}", parts.join("▕▏"))
    }
}
