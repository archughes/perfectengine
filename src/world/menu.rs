//! The menu behind Esc, and the one knob for quality.
//!
//! The menu knows nothing about windows: it takes [`Key`]s and pointer
//! positions, changes the settings it is handed, and says what else to do.

use super::controls::{Group, Mousing, KEYS, TOPICS};
use super::overlay::{Sheet, ADVANCE, ALERT, BAR, KEY, LINE, PAPER, PLAIN, QUIET, TITLE};
use super::renderer::{Quality, OVERLAY_SIZE};

/// Size of the surfels aimed for, in pixels of radius.
pub const FINEST: f32 = 0.4;
pub const COARSEST: f32 = 8.0;

/// One setting that trades picture quality for speed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    Low,
    Medium,
    High,
    Ultra,
}

impl Detail {
    pub const ALL: [Self; 4] = [Self::Low, Self::Medium, Self::High, Self::Ultra];

    pub fn name(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Ultra => "ultra",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|detail| detail.name() == text)
    }

    /// Changes what costs time, and leaves alone what is switched on or off.
    pub fn apply(self, quality: Quality) -> Quality {
        let (lod_pixels, shadow_resolution, shadow_lod_pixels) = match self {
            Self::Low => (1.7, 1024, 5.0),
            Self::Medium => (1.3, 1280, 4.5),
            Self::High => (1.0, 1536, 4.0),
            Self::Ultra => (0.75, 3072, 4.0),
        };
        Quality { lod_pixels, shadow_resolution, shadow_lod_pixels, ..quality }
    }

    /// The level these settings are, or are closest to, and whether exactly.
    pub fn of(quality: &Quality) -> (Self, bool) {
        let level = Self::ALL.into_iter().find(|detail| detail.apply(*quality).shadow_resolution == quality.shadow_resolution);
        let apart = |detail: &Self| (detail.apply(*quality).lod_pixels / quality.lod_pixels).ln().abs();
        let level = level.or_else(|| Self::ALL.into_iter().min_by(|a, b| apart(a).total_cmp(&apart(b)))).unwrap_or(Self::High);
        (level, level.apply(*quality) == *quality)
    }

    pub fn step(self, up: bool) -> Self {
        let index = self as usize;
        Self::ALL[if up { (index + 1).min(3) } else { index.saturating_sub(1) }]
    }
}

/// Makes surfels larger, which is faster, or smaller.
pub fn resize_surfels(quality: &mut Quality, larger: bool) {
    let factor = if larger { 1.1 } else { 1.0 / 1.1 };
    // Whole steps from 1, so that going there and back ends where it began.
    let steps = (quality.lod_pixels * factor).ln() / 1.1f32.ln();
    quality.lod_pixels = 1.1f32.powf(steps.round()).clamp(FINEST, COARSEST);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Back,
}

/// What the menu asks of the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Resume,
    Restart,
    Quit,
    /// Keep [`Menu::choices`] for next time.
    Save,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Main,
    Controls,
    Graphics,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Resume,
    Open(Page),
    Restart,
    Quit,
    MouseSpeed,
    Invert,
    Detail,
    SurfelSize,
    Save,
    Back,
}

/// The settings a menu changes.
pub struct Settings<'a> {
    pub quality: &'a mut Quality,
    pub mousing: &'a mut Mousing,
}

/// What a menu shows but cannot change.
#[derive(Clone, Copy, Debug, Default)]
pub struct Meter {
    /// Seconds per frame.
    pub frame: f32,
    /// Surfels drawn.
    pub splats: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Menu {
    pub page: Page,
    row: usize,
    /// The chosen row needs a second press, because it can't be undone.
    armed: bool,
    /// What became of the last order.
    news: String,
}

const LEFT: u32 = 14;
const TOP: u32 = 34;
const PITCH: u32 = 15;
/// Where values start, and how wide they are.
const VALUES: u32 = 150;
const VALUE_WIDTH: u32 = 124;

impl Menu {
    pub fn open(page: Page) -> Self {
        Self { page, ..Self::default() }
    }

    fn items(&self) -> &'static [Item] {
        match self.page {
            Page::Main => &[Item::Resume, Item::Open(Page::Controls), Item::Open(Page::Graphics), Item::Restart, Item::Quit],
            Page::Controls => &[Item::MouseSpeed, Item::Invert, Item::Save, Item::Back],
            Page::Graphics => &[Item::Detail, Item::SurfelSize, Item::Save, Item::Back],
        }
    }

    fn turn_to(&mut self, page: Page) {
        // Coming back, the row one came through is still chosen.
        let row = match (self.page, page) {
            (Page::Controls, Page::Main) => 1,
            (Page::Graphics, Page::Main) => 2,
            _ => 0,
        };
        *self = Self { page, row, ..Self::default() };
    }

    /// The options this page is about, by the names they have in `.env`.
    pub fn choices(&self, settings: &Settings) -> Vec<(&'static str, Option<String>)> {
        if self.page == Page::Controls {
            let inverted = if settings.mousing.inverted { "on" } else { "off" };
            return vec![("mouse", Some(format!("{:.1}", settings.mousing.speed))), ("invert", Some(inverted.to_owned()))];
        }
        let level = Detail::of(settings.quality).0;
        let plain = level.apply(*settings.quality);
        let own = |differs: bool, value: String| differs.then_some(value);
        vec![
            // `detail` is another name for it; one of them is enough.
            ("detail", None),
            ("preset", Some(level.name().to_owned())),
            ("lod", own(plain.lod_pixels != settings.quality.lod_pixels, format!("{:.2}", settings.quality.lod_pixels))),
            ("shadow", own(plain.shadow_resolution != settings.quality.shadow_resolution, settings.quality.shadow_resolution.to_string())),
        ]
    }

    /// Says how saving went.
    pub fn tell(&mut self, news: String) {
        self.news = news;
    }

    pub fn press(&mut self, key: Key, settings: &mut Settings) -> Option<Order> {
        self.news.clear();
        let count = self.items().len();
        match key {
            Key::Up => (self.row, self.armed) = ((self.row + count - 1) % count, false),
            Key::Down => (self.row, self.armed) = ((self.row + 1) % count, false),
            Key::Left | Key::Right => self.adjust(key == Key::Right, settings),
            Key::Back if self.armed => self.armed = false,
            Key::Back if self.page == Page::Main => return Some(Order::Resume),
            Key::Back => self.turn_to(Page::Main),
            Key::Enter => match self.items()[self.row] {
                Item::Resume => return Some(Order::Resume),
                Item::Open(page) => self.turn_to(page),
                Item::Back => self.turn_to(Page::Main),
                Item::Save => return Some(Order::Save),
                item @ (Item::Restart | Item::Quit) if self.armed => {
                    self.armed = false;
                    return Some(if item == Item::Quit { Order::Quit } else { Order::Restart });
                }
                Item::Restart | Item::Quit => self.armed = true,
                Item::Invert => settings.mousing.inverted = !settings.mousing.inverted,
                // Round and round, for those who only press Enter.
                Item::Detail => {
                    let level = Detail::of(settings.quality).0;
                    let next = if level == Detail::Ultra { Detail::Low } else { level.step(true) };
                    *settings.quality = next.apply(*settings.quality);
                }
                Item::MouseSpeed | Item::SurfelSize => {}
            },
        }
        None
    }

    fn adjust(&mut self, up: bool, settings: &mut Settings) {
        match self.items()[self.row] {
            Item::MouseSpeed => {
                let steps = (settings.mousing.speed * 10.0).round() + if up { 1.0 } else { -1.0 };
                settings.mousing.speed = (steps / 10.0).clamp(0.2, 4.0);
            }
            Item::Invert => settings.mousing.inverted = !settings.mousing.inverted,
            Item::Detail => *settings.quality = Detail::of(settings.quality).0.step(up).apply(*settings.quality),
            Item::SurfelSize => resize_surfels(settings.quality, up),
            _ => {}
        }
    }

    /// Corner and size of the paper: in the middle of the sheet.
    fn paper(&self) -> [u32; 4] {
        let rows = TOP + self.items().len() as u32 * PITCH;
        let (width, height) = match self.page {
            Page::Main => (290, rows + 30),
            Page::Controls => (OVERLAY_SIZE[0], OVERLAY_SIZE[1]),
            Page::Graphics => (400, rows + 66),
        };
        [(OVERLAY_SIZE[0] - width) / 2, (OVERLAY_SIZE[1] - height) / 2, width, height]
    }

    /// `x` and `y` are measured from the corner of the paper.
    fn row_at(&self, x: i32, y: i32) -> Option<usize> {
        let row = (y - TOP as i32 + 4).div_euclid(PITCH as i32);
        ((LEFT as i32 - 6..=(VALUES + VALUE_WIDTH + 10) as i32).contains(&x) && (0..self.items().len() as i32).contains(&row)).then_some(row as usize)
    }

    /// The pointer moved, in the sheet's own pixels.
    pub fn point(&mut self, x: i32, y: i32) {
        let [left, top, ..] = self.paper();
        if let Some(row) = self.row_at(x - left as i32, y - top as i32).filter(|row| *row != self.row) {
            (self.row, self.armed) = (row, false);
        }
    }

    pub fn click(&mut self, x: i32, y: i32, settings: &mut Settings) -> Option<Order> {
        self.point(x, y);
        let [left, top, ..] = self.paper();
        let x = x - left as i32;
        self.row_at(x, y - top as i32)?;
        match self.items()[self.row] {
            // The arrows on either side of a value.
            Item::MouseSpeed | Item::Detail | Item::SurfelSize => {
                self.news.clear();
                if x >= VALUES as i32 - 8 {
                    let right = x >= (VALUES + VALUE_WIDTH / 2) as i32;
                    self.adjust(right, settings);
                }
                None
            }
            _ => self.press(Key::Enter, settings),
        }
    }

    pub fn draw(&self, sheet: &mut Sheet, settings: &Settings, meter: &Meter) {
        sheet.clear();
        let items = self.items();
        let title = match self.page {
            Page::Main => "Paused",
            Page::Controls => "Controls",
            Page::Graphics => "Graphics",
        };
        let [left, top, width, height] = self.paper();
        let left = left + LEFT;
        sheet.fill(left - LEFT, top, width, height, PAPER);
        sheet.text(left, top + 13, title, TITLE);
        for (row, item) in items.iter().enumerate() {
            let y = top + TOP + row as u32 * PITCH;
            let values = left - LEFT + VALUES;
            let chosen = row == self.row;
            if chosen {
                sheet.fill(left - 6, y - 4, VALUES + VALUE_WIDTH + 4, PITCH, BAR);
            }
            let ink = if chosen { TITLE } else { PLAIN };
            let (name, value) = match item {
                Item::Resume => ("Resume", None),
                Item::Open(Page::Controls) => ("Controls", None),
                Item::Open(_) => ("Graphics", None),
                Item::Restart => ("Restart", None),
                Item::Quit => ("Quit", None),
                Item::Back => ("Back", None),
                Item::Save => ("Save for next time", None),
                Item::MouseSpeed => ("Mouse speed", Some(format!("{:.1}", settings.mousing.speed))),
                Item::Invert => ("Invert up and down", Some(if settings.mousing.inverted { "on" } else { "off" }.to_owned())),
                Item::Detail => {
                    let (level, exact) = Detail::of(settings.quality);
                    ("Detail", Some(format!("{}{}", level.name(), if exact { "" } else { ", adjusted" })))
                }
                Item::SurfelSize => ("Surfel size", Some(format!("{:.2} px", settings.quality.lod_pixels))),
            };
            sheet.text(left, y, name, ink);
            if let Some(value) = value {
                sheet.text(values, y, "<", KEY);
                let inset = VALUE_WIDTH.saturating_sub(value.len() as u32 * ADVANCE) / 2;
                sheet.text(values + inset, y, &value, ink);
                sheet.text(values + VALUE_WIDTH - ADVANCE, y, ">", KEY);
            }
            if *item == Item::Save {
                sheet.text(values, y, &self.news, KEY);
            }
            if chosen && self.armed {
                sheet.text(left + 60, y, "sure? Once more: yes. Esc: no", ALERT);
            }
        }
        let y = top + TOP + items.len() as u32 * PITCH + 6;
        match self.page {
            Page::Main => {
                sheet.text(left, y + 4, "Arrows and Enter, or the mouse. Esc: back", QUIET);
            }
            Page::Graphics => {
                let line = format!("{:.1} ms per frame, {:.0} fps", meter.frame * 1000.0, 1.0 / meter.frame.max(1.0e-4));
                sheet.text(left, y + 2, &line, KEY);
                sheet.text(left + 200, y + 2, &format!("{:.1} million surfels", meter.splats as f64 / 1.0e6), QUIET);
                sheet.text(left, y + 2 + LINE * 2, "Detail sets surfels and shadows together.", QUIET);
                sheet.text(left, y + 2 + LINE * 3, "Larger surfels are fewer: faster, but coarser.", QUIET);
            }
            Page::Controls => {
                let middle = OVERLAY_SIZE[0] / 2 + 6;
                list(sheet, left, y + 2, &[Group::Moving, Group::World]);
                list(sheet, middle, y + 2, &[Group::Numbers, Group::Game]);
            }
        }
    }
}

/// Writes the keys of some groups in one column.
pub fn list(sheet: &mut Sheet, x: u32, y: u32, groups: &[Group]) {
    let mut y = y;
    for group in groups {
        sheet.text(x, y, group.title(), TITLE);
        y += LINE + 1;
        for topic in TOPICS.iter().filter(|topic| topic.group == *group) {
            sheet.text(x, y, &topic.keys(), KEY);
            sheet.text(x + (KEYS as u32) * ADVANCE, y, topic.brief, PLAIN);
            y += LINE - 1;
        }
        y += 6;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(test: impl FnOnce(&mut Menu, &mut Settings)) -> (Quality, Mousing) {
        let (mut quality, mut mousing) = (Quality::default(), Mousing::default());
        test(&mut Menu::default(), &mut Settings { quality: &mut quality, mousing: &mut mousing });
        (quality, mousing)
    }

    /// The middle of a row, as the pointer sees it.
    fn spot(menu: &Menu, row: u32, x: u32) -> (i32, i32) {
        let [left, top, ..] = menu.paper();
        ((left + x) as i32, (top + TOP + row * PITCH + 3) as i32)
    }

    #[test]
    fn esc_goes_back_and_quitting_takes_two_presses() {
        with(|menu, settings| {
            assert_eq!(menu.press(Key::Back, settings), Some(Order::Resume));
            menu.press(Key::Down, settings);
            menu.press(Key::Enter, settings);
            assert_eq!(menu.page, Page::Controls);
            assert_eq!(menu.press(Key::Back, settings), None);
            assert_eq!(menu.page, Page::Main);
            menu.press(Key::Up, settings);
            menu.press(Key::Up, settings);
            assert_eq!(menu.press(Key::Enter, settings), None, "once is no answer");
            assert_eq!(menu.press(Key::Back, settings), None, "that was a no");
            assert_eq!(menu.press(Key::Enter, settings), None);
            assert_eq!(menu.press(Key::Enter, settings), Some(Order::Quit));
            // Holding Esc can never quit.
            for _ in 0..9 {
                assert_ne!(menu.press(Key::Back, settings), Some(Order::Quit));
            }
        });
    }

    #[test]
    fn moving_away_forgets_the_first_press() {
        with(|menu, settings| {
            let (x, y) = spot(menu, 3, 40);
            assert_eq!(menu.click(x, y, settings), None);
            let (x, y) = spot(menu, 4, 40);
            assert_eq!(menu.click(x, y, settings), None);
            let (x, y) = spot(menu, 3, 40);
            assert_eq!(menu.click(x, y, settings), None);
            assert_eq!(menu.click(x, y, settings), Some(Order::Restart));
            assert_eq!(menu.click(470, 330, settings), None, "beside the rows");
        });
    }

    #[test]
    fn the_mouse_changes_values_by_their_arrows() {
        let (quality, mousing) = with(|menu, settings| {
            *menu = Menu::open(Page::Graphics);
            let (x, y) = spot(menu, 0, VALUES + 2);
            menu.click(x, y, settings);
            assert_eq!(Detail::of(settings.quality), (Detail::Medium, true));
            let (x, y) = spot(menu, 1, VALUES + VALUE_WIDTH - 2);
            menu.click(x, y, settings);
            *menu = Menu::open(Page::Controls);
            menu.press(Key::Right, settings);
            menu.press(Key::Down, settings);
            menu.press(Key::Enter, settings);
        });
        assert!(quality.lod_pixels > 1.3 && Detail::of(&quality) == (Detail::Medium, false));
        let (mut quality, mut mousing) = (quality, mousing);
        let settings = Settings { quality: &mut quality, mousing: &mut mousing };
        let choices = Menu::open(Page::Graphics).choices(&settings);
        assert_eq!(choices[1], ("preset", Some("medium".to_owned())));
        assert!(choices[2].1.is_some() && choices[3].1.is_none(), "{choices:?}");
        assert_eq!(Menu::open(Page::Controls).choices(&settings)[1], ("invert", Some("on".to_owned())));
        assert!((mousing.speed - 1.1).abs() < 1.0e-5 && mousing.inverted);
    }

    #[test]
    fn detail_levels_get_finer_and_keep_other_switches() {
        let base = Quality { grass: false, ..Quality::default() };
        let sizes = Detail::ALL.map(|detail| detail.apply(base).lod_pixels);
        assert!(sizes.windows(2).all(|pair| pair[0] > pair[1]));
        for detail in Detail::ALL {
            let quality = detail.apply(base);
            assert!(!quality.grass && Detail::of(&quality) == (detail, true));
            assert_eq!(Detail::parse(detail.name()), Some(detail));
        }
        assert_eq!(Detail::High.apply(Quality::default()), Quality::default());
        assert_eq!((Detail::Low.step(false), Detail::Ultra.step(true)), (Detail::Low, Detail::Ultra));
        let mut quality = Quality::default();
        for larger in [true, true, false, false] {
            resize_surfels(&mut quality, larger);
        }
        assert!((quality.lod_pixels - 1.0).abs() < 1.0e-5);
    }

    #[test]
    fn the_list_of_keys_fits_the_sheet() {
        for groups in [[Group::Moving, Group::World], [Group::Numbers, Group::Game]] {
            let rows = TOPICS.iter().filter(|topic| groups.contains(&topic.group)).count() as u32;
            let bottom = TOP + 4 * PITCH + 8 + rows * (LINE - 1) + 2 * (LINE + 1) + 12;
            assert!(bottom <= OVERLAY_SIZE[1], "{bottom}");
        }
        let widest = TOPICS.iter().map(|topic| topic.brief.len()).max().unwrap() + KEYS;
        assert!(LEFT + widest as u32 * ADVANCE <= OVERLAY_SIZE[0] / 2 + 6);
    }
}
