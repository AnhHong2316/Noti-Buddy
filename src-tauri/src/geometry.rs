//! Window placement math, in logical (DPI-independent) pixels like V1's Electron DIPs. Pure functions so the
//! drag behaviour (edge sliding, reaching every screen edge) is tested without a window.

pub const WIN_W: f64 = 280.0;
pub const WIN_H: f64 = 440.0;
/// The character sits this far above the bottom of the window.
const CHAR_BOTTOM_GAP: f64 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// Keeps the whole window inside the work area: the character sits at the bottom of the window,
/// so a window hanging below the screen hides it behind the taskbar.
pub fn clamp_to_area(p: (f64, f64), a: Rect) -> (f64, f64) {
    (p.0.min(a.x + a.w - WIN_W).max(a.x), p.1.min(a.y + a.h - WIN_H).max(a.y))
}

/// Index of the work area a window at `p` (top-left) mostly sits on: the one containing its centre,
/// else the nearest one.
pub fn pick_area(areas: &[Rect], p: (f64, f64)) -> Option<usize> {
    let (cx, cy) = (p.0 + WIN_W / 2.0, p.1 + WIN_H / 2.0);
    if let Some(i) = areas.iter().position(|a| a.contains(cx, cy)) {
        return Some(i);
    }
    let dist = |a: &Rect| {
        let dx = (a.x - cx).max(0.0).max(cx - (a.x + a.w));
        let dy = (a.y - cy).max(0.0).max(cy - (a.y + a.h));
        dx * dx + dy * dy
    };
    areas.iter().enumerate().min_by(|(_, a), (_, b)| dist(a).total_cmp(&dist(b))).map(|(i, _)| i)
}

/// Bottom-right corner of the work area, like V1's default.
pub fn default_position(a: Rect) -> (f64, f64) {
    (a.x + a.w - WIN_W - 24.0, a.y + a.h - WIN_H - 8.0)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DragStep {
    /// Where the window would be with the character in its usual spot (accumulates the raw mouse movement).
    pub drag: (f64, f64),
    /// Where the window really goes.
    pub window: (f64, f64),
    /// Sideways slide of the character inside the window, past a left/right screen edge.
    pub shift: f64,
    /// Upward slide of the character inside the window, past the top screen edge.
    pub lift: f64,
}

/// One mouse movement of (dx, dy). The window follows the cursor but stays inside the work area; past an edge
/// the character slides inside the window instead, so it can still reach every edge of the screen.
pub fn drag_step(drag: (f64, f64), dx: f64, dy: f64, area: Rect, char_w: f64, char_h: f64) -> DragStep {
    let d = (drag.0 + dx, drag.1 + dy);
    let p = clamp_to_area(d, area);
    let cw = if char_w.is_finite() && char_w > 0.0 { char_w } else { WIN_W };
    let ch = if char_h.is_finite() && char_h > 0.0 { char_h } else { WIN_H };
    let x_limit = ((WIN_W - cw) / 2.0).floor().max(0.0);
    let y_limit = (WIN_H - CHAR_BOTTOM_GAP - ch).floor().max(0.0);
    let shift = (d.0 - p.0).clamp(-x_limit, x_limit);
    let lift = (p.1 - d.1).clamp(0.0, y_limit);
    DragStep { drag: (p.0 + shift, p.1 - lift), window: p, shift, lift }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1040.0 };

    #[test]
    fn window_is_clamped_into_the_work_area() {
        assert_eq!(clamp_to_area((-50.0, -50.0), SCREEN), (0.0, 0.0));
        assert_eq!(clamp_to_area((5000.0, 5000.0), SCREEN), (1920.0 - WIN_W, 1040.0 - WIN_H));
        assert_eq!(clamp_to_area((100.0, 200.0), SCREEN), (100.0, 200.0));
        let second = Rect { x: -1920.0, y: 0.0, w: 1920.0, h: 1040.0 };
        assert_eq!(clamp_to_area((-3000.0, 10.0), second), (-1920.0, 10.0));
    }

    #[test]
    fn picks_the_display_under_the_window() {
        let left = Rect { x: -1920.0, y: 0.0, w: 1920.0, h: 1040.0 };
        let areas = [SCREEN, left];
        assert_eq!(pick_area(&areas, (100.0, 100.0)), Some(0));
        assert_eq!(pick_area(&areas, (-1000.0, 100.0)), Some(1));
        // far off to the left of everything: nearest wins
        assert_eq!(pick_area(&areas, (-9000.0, 100.0)), Some(1));
        assert_eq!(pick_area(&[], (0.0, 0.0)), None);
    }

    #[test]
    fn default_is_bottom_right() {
        assert_eq!(default_position(SCREEN), (1920.0 - WIN_W - 24.0, 1040.0 - WIN_H - 8.0));
    }

    #[test]
    fn inside_the_screen_the_window_just_follows() {
        let s = drag_step((500.0, 300.0), 10.0, -5.0, SCREEN, 150.0, 190.0);
        assert_eq!((s.window, s.shift, s.lift), ((510.0, 295.0), 0.0, 0.0));
    }

    #[test]
    fn past_the_left_edge_the_character_slides_inside_the_window() {
        // 150px wide character in a 280px window: it can slide 65px each way
        let s = drag_step((10.0, 300.0), -40.0, 0.0, SCREEN, 150.0, 190.0);
        assert_eq!(s.window.0, 0.0);
        assert_eq!(s.shift, -30.0);
        // dragging further stops at the limit
        let far = drag_step(s.drag, -500.0, 0.0, SCREEN, 150.0, 190.0);
        assert_eq!((far.window.0, far.shift), (0.0, -65.0));
        // and coming back reverses the slide before the window moves
        let back = drag_step(far.drag, 20.0, 0.0, SCREEN, 150.0, 190.0);
        assert_eq!((back.window.0, back.shift), (0.0, -45.0));
    }

    #[test]
    fn past_the_top_edge_the_character_is_lifted() {
        let s = drag_step((500.0, 5.0), 0.0, -30.0, SCREEN, 150.0, 190.0);
        assert_eq!((s.window.1, s.lift), (0.0, 25.0));
        let max = drag_step(s.drag, 0.0, -9999.0, SCREEN, 150.0, 190.0);
        assert_eq!(max.lift, WIN_H - 4.0 - 190.0);
    }

    #[test]
    fn a_character_as_wide_as_the_window_cannot_slide() {
        let s = drag_step((10.0, 300.0), -40.0, 0.0, SCREEN, 280.0, 190.0);
        assert_eq!(s.shift, 0.0);
    }

    #[test]
    fn unknown_character_size_is_safe() {
        let s = drag_step((10.0, 300.0), -40.0, 0.0, SCREEN, f64::NAN, 0.0);
        assert_eq!((s.window.0, s.shift, s.lift), (0.0, 0.0, 0.0));
    }

    #[test]
    fn rect_contains_is_half_open() {
        let r = Rect { x: 10.0, y: 10.0, w: 20.0, h: 20.0 };
        assert!(r.contains(10.0, 10.0) && r.contains(29.9, 29.9));
        assert!(!r.contains(30.0, 15.0) && !r.contains(9.9, 15.0));
    }
}
