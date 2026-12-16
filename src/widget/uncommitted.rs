use std::rc::Rc;

use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Borders, Padding, Paragraph, StatefulWidget, Widget},
};

use crate::{app::AppContext, git::status::StatusType, widget::commit_detail::DiffPreview};

#[derive(Debug, Clone)]
pub struct UncommittedFile {
    pub status: StatusType,
    pub path: String,
    #[allow(dead_code)]
    pub old_path: Option<String>,
    pub additions: usize,
    pub deletions: usize,
}

impl UncommittedFile {
    pub fn status_char(&self) -> &'static str {
        match self.status {
            StatusType::Added => "A",
            StatusType::Modified => "M",
            StatusType::Deleted => "D",
            StatusType::Renamed => "R",
            StatusType::Copied => "C",
            StatusType::Unmerged => "U",
            StatusType::Untracked => "??",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum UncommittedSection {
    #[default]
    Unstaged,
    Staged,
    Untracked,
}

#[derive(Debug, Default)]
pub struct UncommittedState {
    pub section: UncommittedSection,
    pub selected: usize,
    pub offset: usize,
    pub height: usize,
    pub hovered_action: Option<usize>,
    /// Where the diff preview of the right half is scrolled to.
    pub preview: crate::widget::commit_detail::PreviewScroll,
}

#[allow(dead_code)]
impl UncommittedState {
    pub fn select_next(&mut self, total: usize) {
        if self.selected < total.saturating_sub(1) {
            self.selected += 1;
        }
    }

    pub fn select_prev(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    pub fn select_next_global(
        &mut self,
        staged_len: usize,
        unstaged_len: usize,
        untracked_len: usize,
    ) {
        // Order: Staged -> Unstaged -> Untracked, skipping empty sections
        match self.section {
            UncommittedSection::Staged => {
                if self.selected + 1 < staged_len {
                    self.selected += 1;
                } else if unstaged_len > 0 {
                    self.section = UncommittedSection::Unstaged;
                    self.selected = 0;
                } else if untracked_len > 0 {
                    self.section = UncommittedSection::Untracked;
                    self.selected = 0;
                }
            }
            UncommittedSection::Unstaged => {
                if self.selected + 1 < unstaged_len {
                    self.selected += 1;
                } else if untracked_len > 0 {
                    self.section = UncommittedSection::Untracked;
                    self.selected = 0;
                }
            }
            UncommittedSection::Untracked => {
                if self.selected + 1 < untracked_len {
                    self.selected += 1;
                }
            }
        }
    }

    pub fn select_prev_global(
        &mut self,
        staged_len: usize,
        unstaged_len: usize,
        _untracked_len: usize,
    ) {
        // Order: Staged -> Unstaged -> Untracked, skipping empty sections
        match self.section {
            UncommittedSection::Untracked => {
                if self.selected > 0 {
                    self.selected -= 1;
                } else if unstaged_len > 0 {
                    self.section = UncommittedSection::Unstaged;
                    self.selected = unstaged_len - 1;
                } else if staged_len > 0 {
                    self.section = UncommittedSection::Staged;
                    self.selected = staged_len - 1;
                }
            }
            UncommittedSection::Unstaged => {
                if self.selected > 0 {
                    self.selected -= 1;
                } else if staged_len > 0 {
                    self.section = UncommittedSection::Staged;
                    self.selected = staged_len - 1;
                }
            }
            UncommittedSection::Staged => {
                if self.selected > 0 {
                    self.selected -= 1;
                }
            }
        }
    }

    pub fn selected_file<'a>(
        &self,
        unstaged: &'a [UncommittedFile],
        staged: &'a [UncommittedFile],
        untracked: &'a [UncommittedFile],
    ) -> Option<&'a UncommittedFile> {
        match self.section {
            UncommittedSection::Unstaged => unstaged.get(self.selected),
            UncommittedSection::Staged => staged.get(self.selected),
            UncommittedSection::Untracked => untracked.get(self.selected),
        }
    }

    pub fn selected_global_line(
        &self,
        staged_len: usize,
        unstaged_len: usize,
        _untracked_len: usize,
    ) -> usize {
        let staged_rows = if staged_len == 0 { 1 } else { staged_len };
        let unstaged_rows = if unstaged_len == 0 { 1 } else { unstaged_len };
        match self.section {
            UncommittedSection::Staged => self.selected,
            UncommittedSection::Unstaged => staged_rows + 1 + self.selected,
            UncommittedSection::Untracked => staged_rows + 1 + unstaged_rows + 1 + self.selected,
        }
    }

    pub fn ensure_selected_visible(
        &mut self,
        staged_len: usize,
        unstaged_len: usize,
        untracked_len: usize,
    ) {
        let selected_line = self.selected_global_line(staged_len, unstaged_len, untracked_len);
        if selected_line < self.offset {
            self.offset = selected_line;
        } else if selected_line >= self.offset + self.height {
            self.offset = selected_line.saturating_sub(self.height.saturating_sub(1));
        }
    }

    pub fn update_state(&mut self, total_lines: usize, area_height: usize) {
        self.height = area_height;
        self.offset = self.offset.min(total_lines.saturating_sub(area_height));
    }

    pub fn scroll_down(&mut self) {
        self.offset = self.offset.saturating_add(1);
    }

    pub fn scroll_up(&mut self) {
        self.offset = self.offset.saturating_sub(1);
    }
}

pub struct UncommittedWidget<'a> {
    unstaged: &'a [UncommittedFile],
    staged: &'a [UncommittedFile],
    untracked: &'a [UncommittedFile],
    ctx: Rc<AppContext>,
    /// When set, the right half shows this diff instead of the git actions.
    diff_preview: Option<DiffPreview<'a>>,
    /// The right half shows a diff: the file list only takes the width its
    /// contents need, and the diff gets the rest.
    diff_layout: bool,
}

impl<'a> UncommittedWidget<'a> {
    pub fn new(
        unstaged: &'a [UncommittedFile],
        staged: &'a [UncommittedFile],
        untracked: &'a [UncommittedFile],
        ctx: Rc<AppContext>,
    ) -> Self {
        Self {
            unstaged,
            staged,
            untracked,
            ctx,
            diff_preview: None,
            diff_layout: false,
        }
    }

    /// Show the diff of the selected file in the right half.
    pub fn with_diff_preview(mut self, preview: Option<DiffPreview<'a>>) -> Self {
        self.diff_layout |= preview.is_some();
        self.diff_preview = preview;
        self
    }

    /// Lay the panel out for a diff in the right half, even without one to
    /// show yet (the mouse maths of the view use it).
    pub fn with_diff_layout(mut self, diff_layout: bool) -> Self {
        self.diff_layout = diff_layout;
        self
    }

    /// The file list and the right half (diff or git actions) of the panel
    /// drawn in `area`, like the commit details: once the user moved the
    /// border between them it stays where they put it. Otherwise, beside the
    /// git actions the split is 60/40, and beside a diff the file list takes
    /// the width its contents need, at most those 60%, and the diff gets the
    /// rest.
    pub fn columns(&self, area: Rect) -> [Rect; 2] {
        use crate::view::panel_layout;
        let sixty = panel_layout::sixty_percent(area.width);
        let resized = self.ctx.panel_left_width_permille().is_some()
            && panel_layout::left_width_bounds(area.width).is_some();
        let left = if resized {
            self.ctx.panel_left_width(area.width, sixty)
        } else if !self.diff_layout {
            sixty
        } else {
            // The labels, the paddings around the values, and the widest row.
            let needed = 12 + 3 + 3 + self.natural_value_width();
            (needed.min(u16::MAX as usize) as u16)
                .max(crate::widget::commit_detail::MIN_LEFT_WIDTH_BESIDE_DIFF)
                .min((area.width as u32 * 60 / 100) as u16)
        };
        panel_layout::columns(area, left)
    }

    /// Width the file rows need to show every path in full.
    fn natural_value_width(&self) -> usize {
        let files = self
            .staged
            .iter()
            .chain(self.unstaged)
            .chain(self.untracked)
            .map(|f| self.file_line(f, Style::default(), usize::MAX / 2).width());
        let empty = ["(no unstaged changes)"].map(crate::text_fit::width);
        files.chain(empty).max().unwrap_or(0)
    }
}

fn banner_text(conflict_count: usize) -> String {
    let noun = if conflict_count == 1 {
        "conflict"
    } else {
        "conflicts"
    };
    format!(" ⚠  {} {}, press to resolve", conflict_count, noun)
}

/// Rows the conflict banner takes over a file list `files_width` wide (0
/// when there is no conflict). The mouse maths of the view uses it to find
/// the file rows under the banner.
pub fn banner_rows(files_width: u16, conflict_count: usize) -> usize {
    if conflict_count == 0 {
        return 0;
    }
    crate::text_fit::wrap_plain(&banner_text(conflict_count), files_width as usize).len()
}

impl<'a> StatefulWidget for UncommittedWidget<'a> {
    type State = UncommittedState;

    fn render(self, area: Rect, buf: &mut Buffer, state: &mut Self::State) {
        let [files_area, action_bar_area] = self.columns(area);

        self.render_files(files_area, buf, state);
        match &self.diff_preview {
            Some(preview) => crate::widget::commit_detail::render_diff_preview(
                action_bar_area,
                buf,
                preview,
                &self.ctx.color_theme,
                &mut state.preview,
            ),
            None => self.render_action_bar(action_bar_area, buf, state),
        }
    }
}

impl<'a> UncommittedWidget<'a> {
    fn render_files(&self, area: Rect, buf: &mut Buffer, state: &mut UncommittedState) {
        // Files area: top border forms the horizontal separator
        let files_block = Block::default()
            .borders(Borders::TOP)
            .style(Style::default().fg(self.ctx.color_theme.divider_fg));
        let files_inner = files_block.inner(area);
        files_block.render(area, buf);

        // Inner: title + underline + spacer + scrollable content
        let [files_title_area, files_underline_area, _files_spacer_area, scroll_area] =
            Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(0),
            ])
            .areas(files_inner);

        // Render centered title
        let title_text = "Uncommitted Details";
        let title_len = title_text.chars().count() as u16;
        let title_pad = files_title_area.width.saturating_sub(title_len);
        let title_left = title_pad / 2;
        let title_line = Line::from(vec![
            Span::styled(" ".repeat(title_left as usize), Style::default()),
            Span::styled(
                title_text.to_string(),
                Style::default()
                    .fg(self.ctx.color_theme.fg)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        Paragraph::new(title_line).render(files_title_area, buf);

        // Render small underline
        let underline_len = (title_len as usize).saturating_sub(4).max(3);
        let underline_pad = files_underline_area
            .width
            .saturating_sub(underline_len as u16);
        let underline_left = underline_pad / 2;
        let underline_line = Line::from(vec![
            Span::styled(" ".repeat(underline_left as usize), Style::default()),
            Span::styled(
                "─".repeat(underline_len),
                Style::default().fg(self.ctx.color_theme.divider_fg),
            ),
        ]);
        Paragraph::new(underline_line).render(files_underline_area, buf);

        // Conflict banner: rendered above the scrollable content when there are unmerged files
        let conflict_count = self
            .unstaged
            .iter()
            .filter(|f| f.status == StatusType::Unmerged)
            .count();

        // The banner wraps onto as many rows as the width asks for.
        let banner_rows =
            crate::text_fit::wrap_plain(&banner_text(conflict_count), scroll_area.width as usize);
        let (banner_area, content_area) = if conflict_count > 0 {
            let [b, c] = Layout::vertical([
                Constraint::Length(banner_rows.len().min(scroll_area.height as usize) as u16),
                Constraint::Min(0),
            ])
            .areas(scroll_area);
            (Some(b), c)
        } else {
            (None, scroll_area)
        };

        if let Some(banner_area) = banner_area {
            let banner_lines: Vec<Line> = banner_rows
                .into_iter()
                .map(|row| {
                    Line::from(Span::styled(
                        row,
                        Style::default()
                            .fg(self.ctx.color_theme.status_error_fg)
                            .add_modifier(Modifier::BOLD),
                    ))
                })
                .collect();
            Paragraph::new(banner_lines).render(banner_area, buf);
        }

        let [labels_area, value_area] =
            Layout::horizontal([Constraint::Length(12), Constraint::Min(0)]).areas(content_area);

        let (label_lines, value_lines) = self.build_content_lines(state, value_area.width as usize);

        let total_lines = label_lines.len().max(value_lines.len());
        let content_height = scroll_area.height as usize;
        state.update_state(total_lines, content_height);
        state.ensure_selected_visible(self.staged.len(), self.unstaged.len(), self.untracked.len());

        let label_lines: Vec<_> = label_lines.into_iter().skip(state.offset).collect();
        let value_lines: Vec<_> = value_lines.into_iter().skip(state.offset).collect();

        let labels_paragraph = Paragraph::new(label_lines)
            .style(Style::default().fg(self.ctx.color_theme.fg))
            .block(Block::default().padding(Padding::left(2)));
        labels_paragraph.render(labels_area, buf);

        let values_paragraph = Paragraph::new(value_lines)
            .style(Style::default().fg(self.ctx.color_theme.fg))
            .block(Block::default().padding(Padding::new(1, 2, 0, 0)));
        values_paragraph.render(value_area, buf);
    }

    fn build_content_lines(
        &self,
        state: &UncommittedState,
        value_width: usize,
    ) -> (Vec<Line<'static>>, Vec<Line<'static>>) {
        let mut labels: Vec<Line<'static>> = Vec::new();
        let mut values: Vec<Line<'static>> = Vec::new();

        // Order: Staged, Unstaged, Untracked
        let sections = [
            (
                "Staged",
                "(no staged changes)",
                &self.staged,
                UncommittedSection::Staged,
            ),
            (
                "Unstaged",
                "(no unstaged changes)",
                &self.unstaged,
                UncommittedSection::Unstaged,
            ),
            (
                "Untracked",
                "(no untracked files)",
                &self.untracked,
                UncommittedSection::Untracked,
            ),
        ];

        for (idx, (title, empty_msg, files, section)) in sections.iter().enumerate() {
            self.build_section(
                state,
                title,
                empty_msg,
                files,
                *section,
                value_width,
                &mut labels,
                &mut values,
            );
            // Add full-width separator between sections (but not after the last one)
            if idx < sections.len() - 1 {
                labels.push(Line::from(""));
                values.push(self.full_divider(value_width));
            }
        }

        (labels, values)
    }

    fn build_section(
        &self,
        state: &UncommittedState,
        title: &str,
        empty_msg: &str,
        files: &[UncommittedFile],
        section: UncommittedSection,
        value_width: usize,
        labels: &mut Vec<Line<'static>>,
        values: &mut Vec<Line<'static>>,
    ) {
        labels.push(Line::from(Span::styled(
            title.to_string(),
            Style::default()
                .fg(self.ctx.color_theme.fg)
                .add_modifier(Modifier::BOLD),
        )));

        if files.is_empty() {
            values.push(Line::from(Span::styled(
                empty_msg.to_string(),
                Style::default().fg(self.ctx.color_theme.detail_label_fg),
            )));
        } else {
            for (i, file) in files.iter().enumerate() {
                let is_selected = state.section == section && i == state.selected;
                let style = if is_selected {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                };
                values.push(self.file_line(file, style, value_width.saturating_sub(3)));
                if i < files.len() - 1 {
                    labels.push(Line::from(""));
                }
            }
        }
    }

    fn file_line(&self, file: &UncommittedFile, style: Style, width: usize) -> Line<'static> {
        let is_unmerged = file.status == StatusType::Unmerged;
        let status_color = match file.status {
            StatusType::Added => self.ctx.color_theme.detail_file_change_add_fg,
            StatusType::Modified => self.ctx.color_theme.detail_file_change_modify_fg,
            StatusType::Deleted | StatusType::Unmerged => {
                self.ctx.color_theme.detail_file_change_delete_fg
            }
            _ => self.ctx.color_theme.detail_file_change_move_fg,
        };
        let path_style = if matches!(file.status, StatusType::Deleted) {
            Style::default().add_modifier(Modifier::CROSSED_OUT)
        } else {
            Style::default()
        };
        let add_str = if file.additions > 0 {
            format!(" +{}", file.additions)
        } else {
            "".to_string()
        };
        let del_str = if file.deletions > 0 {
            format!(" -{}", file.deletions)
        } else {
            "".to_string()
        };
        // One row per file: the stats and the status stay, the path loses its
        // middle when the row is too narrow.
        let fixed = (if is_unmerged { 2 } else { 0 })
            + 2
            + 1
            + crate::text_fit::width(&add_str)
            + crate::text_fit::width(&del_str);
        let path = crate::text_fit::ellipsize_path(&file.path, width.saturating_sub(fixed).max(1));
        let mut spans: Vec<Span> = Vec::new();
        if is_unmerged {
            spans.push(Span::styled(
                "⚠ ",
                Style::default().fg(self.ctx.color_theme.status_error_fg),
            ));
        }
        spans.push(Span::styled(
            format!("{:2}", file.status_char()),
            Style::default().fg(status_color),
        ));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(path, path_style));
        spans.push(Span::styled(
            add_str,
            Style::default().fg(self.ctx.color_theme.detail_file_change_add_fg),
        ));
        spans.push(Span::styled(
            del_str,
            Style::default().fg(self.ctx.color_theme.detail_file_change_delete_fg),
        ));
        Line::from(spans).style(style)
    }

    fn full_divider(&self, width: usize) -> Line<'static> {
        Line::from("─".repeat(width).fg(self.ctx.color_theme.divider_fg))
    }

    fn render_action_bar(&self, area: Rect, buf: &mut Buffer, state: &UncommittedState) {
        // Action bar with top+left borders forming a corner with the content border
        let action_block = Block::default()
            .borders(Borders::TOP | Borders::LEFT)
            .style(Style::default().fg(self.ctx.color_theme.divider_fg));
        let inner = action_block.inner(area);
        action_block.render(area, buf);

        // Inner: title + underline + spacer + actions
        let [action_title_area, action_underline_area, _action_spacer_area, action_actions_area] =
            Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(0),
            ])
            .areas(inner);

        // Render centered title
        let title_text = "Git Actions";
        let title_len = title_text.chars().count() as u16;
        let title_pad = action_title_area.width.saturating_sub(title_len);
        let title_left = title_pad / 2;
        let title_line = Line::from(vec![
            Span::styled(" ".repeat(title_left as usize), Style::default()),
            Span::styled(
                title_text.to_string(),
                Style::default()
                    .fg(self.ctx.color_theme.fg)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        Paragraph::new(title_line).render(action_title_area, buf);

        // Render small underline
        let underline_len = (title_len as usize).saturating_sub(4).max(3);
        let underline_pad = action_underline_area
            .width
            .saturating_sub(underline_len as u16);
        let underline_left = underline_pad / 2;
        let underline_line = Line::from(vec![
            Span::styled(" ".repeat(underline_left as usize), Style::default()),
            Span::styled(
                "─".repeat(underline_len),
                Style::default().fg(self.ctx.color_theme.divider_fg),
            ),
        ]);
        Paragraph::new(underline_line).render(action_underline_area, buf);

        // Action content padding matching left column
        let action_block = Block::default().padding(Padding::new(2, 1, 0, 0));
        let action_inner = action_block.inner(action_actions_area);
        action_block.render(action_actions_area, buf);

        let actions = &[
            ("Stash", 'i'),
            ("Commit", 'w'),
            ("Clean Untracked", 'v'),
            ("Blame", 'b'),
        ];

        let mut lines = Vec::new();
        for (i, (label, key)) in actions.iter().enumerate() {
            let is_hovered = state.hovered_action == Some(i);
            let style = if is_hovered {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            let key_style = style.add_modifier(Modifier::BOLD);
            lines.push(Line::from(crate::text_fit::ellipsize_spans(
                vec![
                    Span::styled(label.to_string(), style),
                    Span::styled(format!(" ({})", key), key_style),
                ],
                action_inner.width as usize,
            )));
        }

        let paragraph = Paragraph::new(lines).style(Style::default().fg(self.ctx.color_theme.fg));
        paragraph.render(action_inner, buf);
    }
}

#[cfg(test)]
mod banner_tests {
    use super::*;

    #[test]
    fn the_banner_takes_as_many_rows_as_the_panel_asks_for() {
        // No conflict, no banner.
        assert_eq!(banner_rows(60, 0), 0);
        // Wide: one row. Narrow: it wraps, and it never takes a row for nothing.
        assert_eq!(banner_rows(72, 2), 1);
        let narrow = banner_rows(24, 12);
        assert!(narrow >= 2, "{narrow}");
        // The count follows the text that is drawn, wrapped to the file list.
        assert_eq!(
            narrow,
            crate::text_fit::wrap_plain(&banner_text(12), 24).len()
        );
    }
}
