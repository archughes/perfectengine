use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HudClick {
    Outside,
    Consumed,
    Selected(usize),
}

/// Runtime state for the application scene selector and frame-rate overlay.
#[derive(Clone, Debug)]
pub struct HudState {
    pub fps: u32,
    pub selected_index: usize,
    pub dropdown_open: bool,
    pub scroll_offset: usize,
    pub visible: bool,
    pub options: Arc<[String]>,
}

impl Default for HudState {
    fn default() -> Self {
        Self {
            fps: 0,
            selected_index: 0,
            dropdown_open: false,
            scroll_offset: 0,
            visible: false,
            options: Vec::<String>::new().into(),
        }
    }
}

impl HudState {
    pub fn new(options: Arc<[String]>, selected_index: usize) -> Self {
        Self {
            fps: 0,
            selected_index: selected_index.min(options.len().saturating_sub(1)),
            dropdown_open: false,
            scroll_offset: 0,
            visible: true,
            options,
        }
    }

    pub fn set_fps(&mut self, fps: u32) {
        self.fps = fps;
    }

    pub fn set_selected(&mut self, index: usize) {
        if index < self.options.len() {
            self.selected_index = index;
            self.dropdown_open = false;
            self.keep_selection_visible();
        }
    }

    pub fn handle_click(&mut self, x: i32, y: i32) -> HudClick {
        if !self.visible || self.options.is_empty() {
            return HudClick::Outside;
        }

        // Treat the FPS badge as part of the HUD, not a drag surface.
        if (10..=114).contains(&x) && (8..=30).contains(&y) {
            return HudClick::Consumed;
        }

        let inside_x = (10..=310).contains(&x);
        if inside_x && (36..=59).contains(&y) {
            self.dropdown_open = !self.dropdown_open;
            if self.dropdown_open {
                self.keep_selection_visible();
            }
            return HudClick::Consumed;
        }

        if self.dropdown_open && inside_x && y >= 60 {
            let row = ((y - 60) / 20) as usize;
            if row < 12 {
                let index = self.scroll_offset + row;
                if index < self.options.len() {
                    self.selected_index = index;
                    self.dropdown_open = false;
                    return HudClick::Selected(index);
                }
            }
            return HudClick::Consumed;
        }

        if self.dropdown_open {
            self.dropdown_open = false;
        }
        HudClick::Outside
    }

    /// Scroll the open list. Returns true when the wheel was consumed by the menu.
    pub fn scroll(&mut self, delta: i32) -> bool {
        if !self.visible || !self.dropdown_open || delta == 0 {
            return false;
        }

        let visible_rows = self.options.len().min(12);
        let maximum_offset = self.options.len().saturating_sub(visible_rows);
        if delta < 0 {
            self.scroll_offset = self
                .scroll_offset
                .saturating_add(delta.unsigned_abs() as usize)
                .min(maximum_offset);
        } else {
            self.scroll_offset = self.scroll_offset.saturating_sub(delta as usize);
        }
        true
    }

    fn keep_selection_visible(&mut self) {
        let visible_rows = self.options.len().min(12);
        if visible_rows == 0 {
            self.scroll_offset = 0;
        } else if self.selected_index < self.scroll_offset {
            self.scroll_offset = self.selected_index;
        } else if self.selected_index >= self.scroll_offset + visible_rows {
            self.scroll_offset = self.selected_index + 1 - visible_rows;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{HudClick, HudState};
    use std::sync::Arc;

    fn hud(count: usize) -> HudState {
        let options: Vec<String> = (0..count).map(|index| format!("Scene {index}")).collect();
        HudState::new(Arc::from(options), 0)
    }

    #[test]
    fn dropdown_opens_and_selection_closes_it() {
        let mut state = hud(4);
        assert_eq!(state.handle_click(40, 40), HudClick::Consumed);
        assert!(state.dropdown_open);
        assert_eq!(state.handle_click(40, 80), HudClick::Selected(1));
        assert_eq!(state.selected_index, 1);
        assert!(!state.dropdown_open);
    }

    #[test]
    fn first_dropdown_row_can_be_selected_after_switching_scenes() {
        let mut state = hud(4);
        state.selected_index = 2;
        assert_eq!(state.handle_click(40, 40), HudClick::Consumed);
        assert_eq!(state.handle_click(40, 60), HudClick::Selected(0));
        assert_eq!(state.selected_index, 0);
        assert!(!state.dropdown_open);
    }

    #[test]
    fn dropdown_scroll_is_bounded_by_available_options() {
        let mut state = hud(20);
        state.handle_click(40, 40);
        assert!(state.scroll(-100));
        assert_eq!(state.scroll_offset, 8);
        assert!(state.scroll(100));
        assert_eq!(state.scroll_offset, 0);
    }

    #[test]
    fn hidden_hud_does_not_intercept_mouse_input() {
        let mut state = hud(2);
        state.visible = false;
        assert_eq!(state.handle_click(40, 40), HudClick::Outside);
        assert!(!state.scroll(-1));
    }

    #[test]
    fn clicks_on_fps_badge_do_not_start_object_drag() {
        let mut state = hud(2);
        assert_eq!(state.handle_click(20, 15), HudClick::Consumed);
    }
}
