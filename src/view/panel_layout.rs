//! The panel under the graph (commit detail, uncommitted changes) and its two
//! columns, sized automatically or as the user resized them.
//!
//! A resized size is kept as a share of the space, in thousandths: the panel
//! keeps its proportions when the terminal changes size, and a share converts
//! back to the exact number of cells it came from for any terminal under a
//! thousand cells, so every key press moves a border by exactly one cell.
//! Bounds keep both sides readable: when the space is too small for them,
//! the automatic layout is used whatever was saved.

use ratatui::layout::{Constraint, Layout, Rect};

/// Rows the graph keeps above the panel: its two header rows and 3 commits.
pub(crate) const MIN_GRAPH_ROWS: u16 = 5;
/// Rows the panel keeps: its border, title rows and a few lines of content.
pub(crate) const MIN_PANEL_ROWS: u16 = 7;
/// Columns the left column of the panel keeps (labels and a short value).
pub(crate) const MIN_LEFT_COLS: u16 = 35;
/// Columns the right column keeps (a diff or the git actions).
pub(crate) const MIN_RIGHT_COLS: u16 = 25;

/// The height of the panel in a view `area_height` rows high when nobody
/// resized it: at least `preferred` rows, 60 % of the view on a tall
/// terminal, and always 5 rows left to the graph.
pub(crate) fn adaptive_detail_height(
    area_height: u16,
    preferred_height: u16,
    min_height: u16,
) -> u16 {
    let scaled_height = area_height.saturating_mul(3) / 5;
    let target = preferred_height.max(min_height).max(scaled_height);
    target.min(area_height.saturating_sub(5)).max(1)
}

/// The heights the panel can be given in a view `area_height` rows high, or
/// `None` when the view is too small to hold both minimums.
pub(crate) fn height_bounds(area_height: u16) -> Option<(u16, u16)> {
    let max = area_height.checked_sub(MIN_GRAPH_ROWS)?;
    (max >= MIN_PANEL_ROWS).then_some((MIN_PANEL_ROWS, max))
}

/// The widths the left column can be given in a panel `width` columns wide,
/// or `None` when the panel is too narrow to hold both minimums.
pub(crate) fn left_width_bounds(width: u16) -> Option<(u16, u16)> {
    let max = width.checked_sub(MIN_RIGHT_COLS)?;
    (max >= MIN_LEFT_COLS).then_some((MIN_LEFT_COLS, max))
}

/// The height of the panel: the saved share of the view when there is one
/// and the view can hold it, else the automatic height.
pub(crate) fn panel_height(area_height: u16, preferred: u16, permille: Option<u16>) -> u16 {
    match (permille, height_bounds(area_height)) {
        (Some(share), Some((min, max))) => part_of(share, area_height).clamp(min, max),
        _ => adaptive_detail_height(area_height, preferred, 5),
    }
}

/// The graph above, the panel below.
pub(crate) fn split_view(area: Rect, preferred: u16, permille: Option<u16>) -> [Rect; 2] {
    let height = panel_height(area.height, preferred, permille);
    Layout::vertical([Constraint::Min(0), Constraint::Length(height)]).areas(area)
}

/// The width of the left column: the saved share of the panel when there is
/// one and the panel can hold it, else `auto`.
pub(crate) fn left_width(width: u16, permille: Option<u16>, auto: u16) -> u16 {
    match (permille, left_width_bounds(width)) {
        (Some(share), Some((min, max))) => part_of(share, width).clamp(min, max),
        _ => auto.min(width),
    }
}

/// 60 % of `width` rounded to the nearest, the automatic share of the left
/// column (as ratatui's `Percentage(60)` beside a `Percentage(40)` gives it).
pub(crate) fn sixty_percent(width: u16) -> u16 {
    ((width as u32 * 60 + 50) / 100) as u16
}

/// The left and the right column of `area`, the left one `left` wide.
pub(crate) fn columns(area: Rect, left: u16) -> [Rect; 2] {
    Layout::horizontal([Constraint::Length(left.min(area.width)), Constraint::Min(0)]).areas(area)
}

/// `part` of `whole`, in thousandths, rounded to the nearest (1 to 1000).
pub(crate) fn permille_of(part: u16, whole: u16) -> u16 {
    if whole == 0 {
        return 1000;
    }
    let share = (part as u32 * 1000 + whole as u32 / 2) / whole as u32;
    share.clamp(1, 1000) as u16
}

/// The cells `permille` thousandths of `whole` make, rounded to the nearest.
fn part_of(permille: u16, whole: u16) -> u16 {
    ((permille.min(1000) as u32 * whole as u32 + 500) / 1000) as u16
}

/// The footer's short word on the keys that resize the panel, when they are
/// the shift + arrows or the Ctrl + h/j/k/l of the defaults (the help page
/// lists whatever they are).
pub(crate) fn resize_hint(kb: &crate::keybind::KeyBinds) -> Option<&'static str> {
    use crate::event::UserEvent;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let all = |mods: KeyModifiers, codes: [KeyCode; 4]| {
        let events = [
            UserEvent::ResizeLeft,
            UserEvent::ResizeDown,
            UserEvent::ResizeUp,
            UserEvent::ResizeRight,
        ];
        codes
            .into_iter()
            .zip(events)
            .all(|(code, event)| kb.get(&KeyEvent::new(code, mods)) == Some(&event))
    };
    let arrows = [KeyCode::Left, KeyCode::Down, KeyCode::Up, KeyCode::Right];
    let letters = ['h', 'j', 'k', 'l'].map(KeyCode::Char);
    if all(KeyModifiers::SHIFT, arrows) {
        Some("⇧←↓↑→:resize")
    } else if all(KeyModifiers::CONTROL, letters) {
        Some("^hjkl:resize")
    } else {
        None
    }
}

/// Where the borders of the panel are, for the keys and the mouse that move
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PanelGeometry {
    /// The whole view: graph and panel.
    pub view: Rect,
    /// The panel under the graph.
    pub panel: Rect,
    /// The width of the left column of the panel.
    pub left_width: u16,
    /// False when the panel takes the whole view (no graph above it): its
    /// height cannot change.
    pub has_graph: bool,
}

/// A border of the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PanelBorder {
    /// Between the graph and the panel.
    Top,
    /// Between the two columns of the panel.
    Middle,
}

/// What moving a border asks of the saved sizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resize {
    /// The new share of the view the panel takes.
    Height(u16),
    /// The new share of the panel the left column takes.
    LeftWidth(u16),
    /// The border is already as far as it can go.
    AtBound,
    /// The view is too small for the border to move at all.
    TooSmall,
}

impl PanelGeometry {
    /// The border under the mouse at (`col`, `row`), if any.
    pub fn border_at(&self, col: u16, row: u16) -> Option<PanelBorder> {
        let p = self.panel;
        if col < p.x || col >= p.x + p.width || row < p.y || row >= p.y + p.height {
            return None;
        }
        if row == p.y && self.has_graph {
            return Some(PanelBorder::Top);
        }
        // The right column draws its border on its first column.
        (col == p.x + self.left_width && row > p.y).then_some(PanelBorder::Middle)
    }

    /// Moves the border between the graph and the panel by `rows` (up when
    /// negative: the panel grows).
    pub fn move_top(&self, rows: i32) -> Resize {
        // Without a graph the panel already takes the whole view.
        if !self.has_graph {
            return Resize::AtBound;
        }
        let Some((min, max)) = height_bounds(self.view.height) else {
            return Resize::TooSmall;
        };
        let now = self.panel.height as i32;
        let new = (now - rows).clamp(min as i32, max as i32) as u16;
        if new as i32 == now {
            return Resize::AtBound;
        }
        Resize::Height(permille_of(new, self.view.height))
    }

    /// Puts the border between the graph and the panel on `row`.
    pub fn drag_top_to(&self, row: u16) -> Resize {
        self.move_top(row as i32 - self.panel.y as i32)
    }

    /// Moves the border between the two columns by `cols` (left when
    /// negative: the right column grows).
    pub fn move_middle(&self, cols: i32) -> Resize {
        let Some((min, max)) = left_width_bounds(self.panel.width) else {
            return Resize::TooSmall;
        };
        let now = self.left_width as i32;
        let new = (now + cols).clamp(min as i32, max as i32) as u16;
        if new as i32 == now {
            return Resize::AtBound;
        }
        Resize::LeftWidth(permille_of(new, self.panel.width))
    }

    /// Puts the border between the two columns on `col`.
    pub fn drag_middle_to(&self, col: u16) -> Resize {
        self.move_middle(col as i32 - (self.panel.x + self.left_width) as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_detail_height_grows_on_tall_terminals() {
        assert_eq!(adaptive_detail_height(80, 16, 10), 48);
    }

    #[test]
    fn adaptive_detail_height_respects_min() {
        assert_eq!(adaptive_detail_height(10, 16, 10), 5);
    }

    #[test]
    fn adaptive_detail_height_small_terminal_clamps() {
        assert_eq!(adaptive_detail_height(8, 16, 10), 3);
    }

    #[test]
    fn adaptive_detail_height_never_zero() {
        assert_eq!(adaptive_detail_height(1, 1, 1), 1);
    }

    #[test]
    fn a_share_gives_back_the_cells_it_came_from() {
        for whole in 1..1000u16 {
            for part in 0..=whole {
                let share = permille_of(part, whole);
                // A share is never 0: 0 cells come back as the minimum.
                if part == 0 {
                    continue;
                }
                assert_eq!(part_of(share, whole), part, "{part}/{whole}");
            }
        }
    }

    #[test]
    fn without_a_saved_size_the_layout_is_the_automatic_one() {
        for h in 0..200u16 {
            assert_eq!(panel_height(h, 20, None), adaptive_detail_height(h, 20, 5));
        }
        assert_eq!(left_width(120, None, 72), 72);
        // The automatic width never goes past the panel.
        assert_eq!(left_width(30, None, 50), 30);
    }

    #[test]
    fn a_saved_size_stays_in_its_bounds() {
        for h in 0..300u16 {
            for share in [1u16, 10, 100, 333, 500, 900, 999, 1000] {
                let height = panel_height(h, 20, Some(share));
                match height_bounds(h) {
                    Some((min, max)) => {
                        assert!(height >= min && height <= max, "{h} {share} {height}");
                        assert!(h - height >= MIN_GRAPH_ROWS);
                    }
                    // Too small: the automatic height, whatever was saved.
                    None => assert_eq!(height, adaptive_detail_height(h, 20, 5)),
                }
                assert!(height <= h.max(1));
            }
        }
        for w in 0..400u16 {
            for share in [1u16, 10, 100, 333, 500, 900, 999, 1000] {
                let left = left_width(w, Some(share), sixty_percent(w));
                match left_width_bounds(w) {
                    Some((min, max)) => {
                        assert!(left >= min && left <= max, "{w} {share} {left}");
                        assert!(w - left >= MIN_RIGHT_COLS);
                    }
                    None => assert_eq!(left, sixty_percent(w)),
                }
                assert!(left <= w);
            }
        }
    }

    #[test]
    fn sixty_percent_is_the_split_the_layout_always_had() {
        for width in 0..500u16 {
            let [left, _] =
                Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)])
                    .areas::<2>(Rect::new(0, 0, width, 1));
            assert_eq!(sixty_percent(width), left.width, "{width}");
        }
    }

    #[test]
    fn the_bounds_need_room_for_both_sides() {
        assert_eq!(height_bounds(11), None);
        assert_eq!(height_bounds(12), Some((7, 7)));
        assert_eq!(height_bounds(40), Some((7, 35)));
        assert_eq!(left_width_bounds(59), None);
        assert_eq!(left_width_bounds(60), Some((35, 35)));
        assert_eq!(left_width_bounds(120), Some((35, 95)));
    }

    fn geometry() -> PanelGeometry {
        // A 40-row view: the graph on rows 0-19, the panel on rows 20-39.
        PanelGeometry {
            view: Rect::new(0, 0, 120, 40),
            panel: Rect::new(0, 20, 120, 20),
            left_width: 72,
            has_graph: true,
        }
    }

    #[test]
    fn a_key_moves_a_border_by_one_cell() {
        let g = geometry();
        // Up: the panel grows by one row.
        let Resize::Height(share) = g.move_top(-1) else {
            panic!()
        };
        assert_eq!(panel_height(40, 20, Some(share)), 21);
        let Resize::Height(share) = g.move_top(1) else {
            panic!()
        };
        assert_eq!(panel_height(40, 20, Some(share)), 19);
        // Right: the left column grows by one column.
        let Resize::LeftWidth(share) = g.move_middle(1) else {
            panic!()
        };
        assert_eq!(left_width(120, Some(share), 0), 73);
        let Resize::LeftWidth(share) = g.move_middle(-1) else {
            panic!()
        };
        assert_eq!(left_width(120, Some(share), 0), 71);
    }

    #[test]
    fn a_border_stops_at_its_bounds() {
        let g = geometry();
        let Resize::Height(share) = g.move_top(-100) else {
            panic!()
        };
        assert_eq!(panel_height(40, 20, Some(share)), 35);
        let Resize::Height(share) = g.move_top(100) else {
            panic!()
        };
        assert_eq!(panel_height(40, 20, Some(share)), 7);
        let at_top = PanelGeometry {
            panel: Rect::new(0, 5, 120, 35),
            ..g
        };
        assert_eq!(at_top.move_top(-1), Resize::AtBound);
        let at_right = PanelGeometry {
            left_width: 95,
            ..g
        };
        assert_eq!(at_right.move_middle(1), Resize::AtBound);
        let Resize::LeftWidth(share) = g.move_middle(-100) else {
            panic!()
        };
        assert_eq!(left_width(120, Some(share), 0), 35);
    }

    #[test]
    fn a_small_view_cannot_be_resized() {
        let tiny = PanelGeometry {
            view: Rect::new(0, 0, 50, 11),
            panel: Rect::new(0, 6, 50, 5),
            left_width: 30,
            has_graph: true,
        };
        assert_eq!(tiny.move_top(-1), Resize::TooSmall);
        assert_eq!(tiny.move_middle(1), Resize::TooSmall);
        let alone = PanelGeometry {
            has_graph: false,
            ..geometry()
        };
        assert_eq!(alone.move_top(-1), Resize::AtBound);
        assert_eq!(alone.border_at(10, 20), None);
    }

    #[test]
    fn the_footer_names_the_default_resize_keys() {
        let kb = crate::keybind::KeyBinds::new(None);
        assert_eq!(resize_hint(&kb), Some("⇧←↓↑→:resize"));
        // Rebound: the footer says nothing rather than something wrong.
        let user: crate::keybind::KeyBinds =
            toml::from_str("resize_up = [\"alt-k\"]").expect("keybind");
        assert_eq!(
            resize_hint(&crate::keybind::KeyBinds::new(Some(user))),
            None
        );
    }

    #[test]
    fn the_mouse_finds_the_borders() {
        let g = geometry();
        assert_eq!(g.border_at(0, 20), Some(PanelBorder::Top));
        assert_eq!(g.border_at(119, 20), Some(PanelBorder::Top));
        assert_eq!(g.border_at(72, 25), Some(PanelBorder::Middle));
        assert_eq!(g.border_at(71, 25), None);
        assert_eq!(g.border_at(73, 25), None);
        assert_eq!(g.border_at(10, 19), None);
        assert_eq!(g.border_at(10, 40), None);
        // A drag puts the border where the mouse is.
        let Resize::Height(share) = g.drag_top_to(10) else {
            panic!()
        };
        assert_eq!(panel_height(40, 20, Some(share)), 30);
        let Resize::LeftWidth(share) = g.drag_middle_to(60) else {
            panic!()
        };
        assert_eq!(left_width(120, Some(share), 0), 60);
        assert_eq!(g.drag_top_to(20), Resize::AtBound);
    }
}
