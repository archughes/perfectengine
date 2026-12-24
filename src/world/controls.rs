//! Which key does what, and how key presses become movements.
//!
//! [`BINDINGS`] is the only place where a key is tied to an action, and
//! [`TOPICS`] the only one where actions are described. The list on screen,
//! the menu and the tables in WORLD.md all come from these two.
//!
//! Keys are positions on the keyboard, so WASD lies under the same fingers on
//! every layout. A browser acts on some keys itself: Ctrl+W closes the tab. So
//! Ctrl only ever repeats what another key does, and nothing uses Alt, F5,
//! F11, F12 or Backspace.

use sdl2::keyboard::Scancode;
use sdl2::mouse::MouseButton;

use super::places::bearing;
use super::play::Play;
use super::player::{Controls, Gait};
use super::sandbox::Tool;
use super::scenes::World;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Forward,
    Back,
    Left,
    Right,
    Look,
    Zoom,
    View,
    Sprint,
    Jump,
    Crouch,
    Dash,
    Strike,
    Throw,
    Use,
    Fly,
    /// The number row: 1 to 9, then 0.
    Slot(u8),
    StartOver,
    Panel,
    Menu,
    Console,
    HourBack,
    HourOn,
    SeasonBack,
    SeasonOn,
    WindDown,
    WindUp,
    CloudsDown,
    CloudsUp,
    Lapse,
    Pause,
    FreeCamera,
    Screenshot,
    DebugView,
    LessDetail,
    MoreDetail,
    Occlusion,
    Shadows,
    Grass,
    Regrow,
}

/// Something a hand can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Key(Scancode),
    Mouse(MouseButton),
    Wheel,
    Motion,
}

pub struct Binding {
    pub action: Action,
    /// The first is the one shown.
    pub keys: &'static [Press],
    /// More keys for the same, which a browser would keep to itself.
    pub desktop: &'static [Press],
}

const fn bind(action: Action, keys: &'static [Press]) -> Binding {
    Binding { action, keys, desktop: &[] }
}

use Press::{Key, Mouse};

pub const BINDINGS: &[Binding] = &[
    bind(Action::Forward, &[Key(Scancode::W), Key(Scancode::Up)]),
    bind(Action::Left, &[Key(Scancode::A), Key(Scancode::Left)]),
    bind(Action::Back, &[Key(Scancode::S), Key(Scancode::Down)]),
    bind(Action::Right, &[Key(Scancode::D), Key(Scancode::Right)]),
    bind(Action::Look, &[Press::Motion]),
    bind(Action::Zoom, &[Press::Wheel]),
    bind(Action::View, &[Key(Scancode::V), Mouse(MouseButton::Middle)]),
    bind(Action::Sprint, &[Key(Scancode::LShift), Key(Scancode::RShift)]),
    bind(Action::Jump, &[Key(Scancode::Space)]),
    Binding { action: Action::Crouch, keys: &[Key(Scancode::C)], desktop: &[Key(Scancode::LCtrl), Key(Scancode::RCtrl)] },
    bind(Action::Dash, &[Key(Scancode::Q), Mouse(MouseButton::X1)]),
    bind(Action::Strike, &[Mouse(MouseButton::Left)]),
    bind(Action::Throw, &[Mouse(MouseButton::Right)]),
    bind(Action::Use, &[Key(Scancode::E)]),
    bind(Action::Fly, &[Key(Scancode::F)]),
    bind(Action::Slot(1), &[Key(Scancode::Num1)]),
    bind(Action::Slot(2), &[Key(Scancode::Num2)]),
    bind(Action::Slot(3), &[Key(Scancode::Num3)]),
    bind(Action::Slot(4), &[Key(Scancode::Num4)]),
    bind(Action::Slot(5), &[Key(Scancode::Num5)]),
    bind(Action::Slot(6), &[Key(Scancode::Num6)]),
    bind(Action::Slot(7), &[Key(Scancode::Num7)]),
    bind(Action::Slot(8), &[Key(Scancode::Num8)]),
    bind(Action::Slot(9), &[Key(Scancode::Num9)]),
    bind(Action::Slot(0), &[Key(Scancode::Num0)]),
    bind(Action::StartOver, &[Key(Scancode::R)]),
    bind(Action::Panel, &[Key(Scancode::Tab)]),
    bind(Action::Menu, &[Key(Scancode::Escape)]),
    bind(Action::Console, &[Key(Scancode::Grave)]),
    bind(Action::HourBack, &[Key(Scancode::LeftBracket)]),
    bind(Action::HourOn, &[Key(Scancode::RightBracket)]),
    bind(Action::SeasonBack, &[Key(Scancode::Comma)]),
    bind(Action::SeasonOn, &[Key(Scancode::Period)]),
    bind(Action::WindDown, &[Key(Scancode::Minus)]),
    bind(Action::WindUp, &[Key(Scancode::Equals)]),
    bind(Action::CloudsDown, &[Key(Scancode::Semicolon)]),
    bind(Action::CloudsUp, &[Key(Scancode::Apostrophe)]),
    bind(Action::Lapse, &[Key(Scancode::Backslash)]),
    bind(Action::Pause, &[Key(Scancode::P)]),
    bind(Action::FreeCamera, &[Key(Scancode::B)]),
    bind(Action::Screenshot, &[Key(Scancode::F2)]),
    bind(Action::DebugView, &[Key(Scancode::F3)]),
    bind(Action::LessDetail, &[Key(Scancode::F6)]),
    bind(Action::MoreDetail, &[Key(Scancode::F7)]),
    bind(Action::Occlusion, &[Key(Scancode::O)]),
    bind(Action::Shadows, &[Key(Scancode::L)]),
    bind(Action::Grass, &[Key(Scancode::K)]),
    bind(Action::Regrow, &[Key(Scancode::N)]),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Moving,
    Numbers,
    World,
    Game,
}

impl Group {
    pub const ALL: [Self; 4] = [Self::Moving, Self::Numbers, Self::World, Self::Game];

    pub fn title(self) -> &'static str {
        match self {
            Self::Moving => "Moving and fighting",
            Self::Numbers => "Number row",
            Self::World => "World",
            Self::Game => "Game and engine",
        }
    }
}

pub struct Topic {
    pub group: Group,
    pub actions: &'static [Action],
    /// For the screen: at most [`BRIEF`] letters.
    pub brief: &'static str,
    /// For WORLD.md.
    pub text: &'static str,
}

/// Room for a description, and for the names of keys, in the list on screen.
pub const BRIEF: usize = 26;
pub const KEYS: usize = 12;

const fn topic(group: Group, actions: &'static [Action], brief: &'static str, text: &'static str) -> Topic {
    Topic { group, actions, brief, text }
}

pub const TOPICS: &[Topic] = &[
    topic(Group::Moving, &[Action::Forward, Action::Left, Action::Back, Action::Right], "run (or the arrow keys)", "run"),
    topic(Group::Moving, &[Action::Look], "look around", "look around, after a click into the window"),
    topic(Group::Moving, &[Action::Zoom], "nearer, farther", "nearer or farther; all the way in is her own view"),
    topic(Group::Moving, &[Action::View], "her eyes, or from behind", "switch between her own eyes and the view from behind"),
    topic(Group::Moving, &[Action::Sprint], "sprint; keep on to surge", "sprint. Keep going and it builds into a surge of 38 m/s, trailing afterimages"),
    topic(Group::Moving, &[Action::Jump], "jump; hold to glide", "jump; hold it to glide on the cape. Up when flying"),
    topic(Group::Moving, &[Action::Crouch], "tap: walk. Hold: wind up", "tap to switch between walking and running. Stand and hold it to wind up, then `Space`: a giant leap, about 40 m up. Down when flying"),
    topic(Group::Moving, &[Action::Dash], "dash", "dash where you are heading"),
    topic(Group::Moving, &[Action::Strike], "cut; click on to combine", "cut whatever is in reach; keep clicking for a three-cut combination"),
    topic(Group::Moving, &[Action::Throw], "throw the cut", "throw the cut up to 26 m"),
    topic(Group::Moving, &[Action::Use], "use: the boat, tea", "use what is near. At the rowing boat: get in, row with `WASD`, and get out again. At the red umbrella: take tea, and get up again. For 90 seconds afterwards she runs 25% faster, the boost fading over the last four"),
    topic(Group::Moving, &[Action::Fly], "fly; Space up, C down", "fly, or stop flying"),
    topic(Group::Numbers, &[Action::Slot(1)], "draw or sheathe the sword", "draw the sword and keep it in hand, or sheathe it"),
    topic(Group::Numbers, &[Action::Slot(2)], "three cuts in a row", "the three-cut combination"),
    topic(Group::Numbers, &[Action::Slot(3)], "throw a cut", "throw a cut"),
    topic(Group::Numbers, &[Action::Slot(4)], "dash and cut", "dash strike: the cut lands at the end of the dash and reaches farther"),
    topic(Group::Numbers, &[Action::Slot(5)], "giant leap", "giant leap: winds up and jumps by itself. `Space` jumps early, `Q` or a cut calls it off"),
    topic(Group::Numbers, &[Action::Slot(6)], "take off, then glide", "take off; in the air, glide without holding `Space`"),
    topic(Group::Numbers, &[Action::Slot(7)], "sit down to tea", "tea, at the red umbrella; says where that is if it is far"),
    topic(Group::Numbers, &[Action::Slot(8)], "spade", "the spade, which lies by the boat with the bucket: `Left click` digs, `Right click` digs into the bucket. Again puts both down"),
    topic(Group::Numbers, &[Action::Slot(9)], "bucket", "the bucket: `Left click` fills it with sand or water, pours it or turns it out, `Right click` builds a wall or decorates"),
    topic(Group::Numbers, &[Action::Slot(0)], "empty hands", "put everything away"),
    topic(Group::World, &[Action::HourBack, Action::HourOn], "time of day", "time of day"),
    topic(Group::World, &[Action::SeasonBack, Action::SeasonOn], "season", "season"),
    topic(Group::World, &[Action::WindDown, Action::WindUp], "wind", "wind"),
    topic(Group::World, &[Action::CloudsDown, Action::CloudsUp], "clouds", "clouds"),
    topic(Group::World, &[Action::Lapse], "days and seasons fly by", "time-lapse: days and seasons fly by"),
    topic(Group::World, &[Action::Pause], "hold wind and waves still", "hold wind and waves still"),
    topic(Group::World, &[Action::FreeCamera], "free camera", "free camera: `WASD`, `Space` and `C` move it, `Shift` faster"),
    topic(Group::Game, &[Action::Menu], "menu, and back", "menu; the game waits. Again goes back"),
    topic(Group::Game, &[Action::Console], "console: type help", "console; type `help`"),
    topic(Group::Game, &[Action::Panel], "this list, or nothing", "status line, full list of keys, or nothing"),
    topic(Group::Game, &[Action::StartOver], "hold it: start over", "hold for a second to start over with everything mended"),
    topic(Group::Game, &[Action::Screenshot], "save a picture", "save a picture"),
    topic(Group::Game, &[Action::LessDetail, Action::MoreDetail], "less, more detail", "less or more detail: minimum, low, medium, high, ultra"),
    topic(Group::Game, &[Action::DebugView], "debug views", "debug views"),
    topic(Group::Game, &[Action::Occlusion, Action::Shadows, Action::Grass], "culling, shadows, grass", "occlusion culling, shadows and grass on or off"),
    topic(Group::Game, &[Action::Regrow], "regrow the tree", "regrow the tree (`scene=grow`)"),
];

fn binding(action: Action) -> Option<&'static Binding> {
    BINDINGS.iter().find(|binding| binding.action == action)
}

pub fn action_of(press: Press) -> Option<Action> {
    BINDINGS.iter().find(|binding| binding.keys.contains(&press) || binding.desktop.contains(&press)).map(|binding| binding.action)
}

pub fn name_of(press: Press) -> String {
    match press {
        Press::Wheel => "Wheel".to_owned(),
        Press::Motion => "Mouse".to_owned(),
        Mouse(MouseButton::Left) => "Left click".to_owned(),
        Mouse(MouseButton::Right) => "Right click".to_owned(),
        Mouse(MouseButton::Middle) => "Middle click".to_owned(),
        Mouse(_) => "Side button".to_owned(),
        Key(Scancode::LShift | Scancode::RShift) => "Shift".to_owned(),
        Key(Scancode::LCtrl | Scancode::RCtrl) => "Ctrl".to_owned(),
        Key(Scancode::Escape) => "Esc".to_owned(),
        Key(code) => code.name().to_owned(),
    }
}

/// The key to show for an action.
pub fn key_name(action: Action) -> String {
    binding(action).map_or_else(String::new, |binding| name_of(binding.keys[0]))
}

impl Topic {
    pub fn keys(&self) -> String {
        self.actions.iter().map(|action| key_name(*action)).collect::<Vec<_>>().join(" ")
    }

    fn others(&self, pick: fn(&Binding) -> &'static [Press]) -> String {
        let mut names: Vec<String> = Vec::new();
        for press in self.actions.iter().filter_map(|action| binding(*action)).flat_map(pick) {
            let name = match name_of(*press) {
                // A backtick in backticks takes two of them.
                name if name == "`" => "`` ` ``".to_owned(),
                name => format!("`{name}`"),
            };
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names.join(" ")
    }
}

/// The tables in WORLD.md.
pub fn markdown() -> String {
    let mut out = String::new();
    for group in Group::ALL {
        out += &format!("| {} | |\n|---|---|\n", group.title());
        for topic in TOPICS.iter().filter(|topic| topic.group == group) {
            let keys = topic.others(|binding| &binding.keys[..1]);
            let also = topic.others(|binding| &binding.keys[1..]);
            let also = if also.is_empty() || also == keys { String::new() } else { format!(" or {also}") };
            let desktop = topic.others(|binding| binding.desktop);
            let desktop = if desktop.is_empty() { String::new() } else { format!(". {desktop} does the same") };
            out += &format!("| {keys}{also} | {}{desktop} |\n", topic.text);
        }
        out.push('\n');
    }
    out
}

/// What is held down at the moment.
#[derive(Clone, Debug, Default)]
pub struct Input {
    down: Vec<Press>,
}

impl Input {
    /// Notes a press. Returns the action it starts; repeats start nothing.
    pub fn press(&mut self, press: Press) -> Option<Action> {
        if self.down.contains(&press) {
            return None;
        }
        self.down.push(press);
        action_of(press)
    }

    /// Notes a release. Returns the action that ends, unless another key for
    /// it is still down.
    pub fn release(&mut self, press: Press) -> Option<Action> {
        self.down.retain(|other| *other != press);
        action_of(press).filter(|action| !self.held(*action))
    }

    /// Lets go of everything, as when the window loses the keyboard.
    pub fn clear(&mut self) {
        self.down.clear();
    }

    pub fn held(&self, action: Action) -> bool {
        self.down.iter().any(|press| action_of(*press) == Some(action))
    }

    pub fn axis(&self, positive: Action, negative: Action) -> f32 {
        f32::from(self.held(positive)) - f32::from(self.held(negative))
    }
}

/// How the mouse turns the view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mousing {
    pub speed: f32,
    /// Pushing the mouse away looks down.
    pub inverted: bool,
}

impl Default for Mousing {
    fn default() -> Self {
        Self { speed: 1.0, inverted: false }
    }
}

impl Mousing {
    /// Yaw and pitch for a movement in pixels. Slower when zoomed in, so a
    /// movement always covers the same share of the picture.
    pub fn turn(self, right: i32, down: i32, fov: f32) -> (f32, f32) {
        let gain = fov * 0.0022 * self.speed;
        (right as f32 * gain, down as f32 * gain * if self.inverted { 1.0 } else { -1.0 })
    }
}

/// Something that takes several moments and runs by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stunt {
    Combination,
    DashStrike,
    Leap,
}

/// A tap of the crouch key is at most this long.
const TAP: f32 = 0.25;
/// A dash asked for this long before she can is made as soon as she can.
const DASH_BUFFER: f32 = 0.25;
/// How long `R` must be held.
const HOLD_TO_RESTART: f32 = 0.9;
const NOTICE_TIME: f32 = 2.5;

/// Turns presses into movement: everything between the keys and [`Play`].
#[derive(Clone, Debug)]
pub struct Pilot {
    /// The sword stays in her hand.
    sword_out: bool,
    /// Running is off until the key is tapped again.
    pub walking: bool,
    /// How long the crouch key has been down; None once it did something else.
    crouched: Option<f32>,
    jump_tapped: bool,
    dash_due: f32,
    gliding: bool,
    stunt: Option<(Stunt, f32)>,
    restart: f32,
    notice: Option<(String, f32)>,
    /// Zoom to go back to from her own eyes.
    behind: f32,
    /// The buttons for the tool in her hands: just tapped, and already down.
    work_tapped: [bool; 2],
    working: [bool; 2],
}

impl Default for Pilot {
    fn default() -> Self {
        Self {
            sword_out: false, walking: false, crouched: None, jump_tapped: false, dash_due: 0.0, gliding: false,
            stunt: None, restart: 0.0, notice: None, behind: 4.2, work_tapped: [false; 2], working: [false; 2],
        }
    }
}

impl Pilot {
    /// Tells the player something for a few seconds.
    pub fn say(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), NOTICE_TIME));
    }

    /// An action begins.
    pub fn tap(&mut self, action: Action, play: &mut Play, world: &World) {
        match action {
            Action::Strike if play.tool().is_some() => self.work_tapped[0] = true,
            Action::Throw if play.tool().is_some() => self.work_tapped[1] = true,
            Action::Strike | Action::Throw => {
                self.stunt = None;
                play.slash(action == Action::Throw);
            }
            Action::Dash => (self.stunt, self.dash_due) = (None, DASH_BUFFER),
            Action::Jump => {
                // A leap in preparation goes with what it has gathered.
                self.stunt = None;
                (self.jump_tapped, self.gliding) = (true, false);
            }
            Action::Crouch => self.crouched = Some(0.0),
            Action::Sprint => self.walking = false,
            Action::Fly => {
                (self.stunt, self.gliding) = (None, false);
                play.player.toggle_flight();
            }
            Action::Use => match usable(play, world) {
                Some(thing) => thing.employ(play, world),
                None => self.say("Nothing to use here"),
            },
            Action::View => {
                if play.follow.first_person() {
                    play.follow.zoom = self.behind;
                } else {
                    self.behind = play.follow.zoom;
                    play.follow.zoom = 0.7;
                }
            }
            Action::Slot(slot) => self.pick(slot, play, world),
            _ => {}
        }
    }

    /// An action ends.
    pub fn release(&mut self, action: Action, play: &Play) {
        if action == Action::Crouch && self.crouched.take().is_some_and(|held| held < TAP) && !play.player.flying {
            self.walking = !self.walking;
            self.say(if self.walking { "Walking" } else { "Running" });
        }
    }

    /// The number row.
    fn pick(&mut self, slot: u8, play: &mut Play, world: &World) {
        self.stunt = None;
        // The blade and the empty hand leave spade and bucket behind.
        if let (0..=4, Some(tool)) = (slot, play.tool()) {
            play.take_tool(tool, world);
        }
        let afoot = play.player.gait == Gait::Ground && !play.drinking() && !play.aboard();
        match slot {
            1 if play.hero.sword_drawn() => {
                self.sword_out = false;
                play.hero.sheathe();
            }
            1 => self.sword_out = true,
            2 => self.stunt = Some((Stunt::Combination, 0.0)),
            3 => play.slash(true),
            4 => self.stunt = Some((Stunt::DashStrike, 0.0)),
            5 if afoot => self.stunt = Some((Stunt::Leap, 0.0)),
            5 => self.say("Stand on the ground to leap"),
            6 if play.drinking() || play.aboard() => {}
            6 => match play.player.gait {
                Gait::Fly => {
                    play.player.toggle_flight();
                    self.gliding = true;
                }
                Gait::Air | Gait::Glide => self.gliding = !self.gliding,
                Gait::Ground | Gait::Swim => play.player.toggle_flight(),
            },
            7 if play.drinking() || play.near_tea(world) => play.take_tea(world),
            7 => {
                let text = match &world.tea {
                    Some(tea) => {
                        let at = play.player.position;
                        format!("Tea is under the red umbrella, {:.0} m {}", (tea.seat - at).length(), bearing(at, play.follow.yaw, tea.seat))
                    }
                    None => "There is no tea here".to_owned(),
                };
                self.say(text);
            }
            0 => {
                self.sword_out = false;
                play.hero.sheathe();
            }
            _ => {
                self.sword_out = false;
                play.hero.sheathe();
                play.take_tool(if slot == 8 { Tool::Spade } else { Tool::Bucket }, world);
            }
        }
    }

    /// Movement for this frame. Call once per frame, before `Play::update`.
    pub fn drive(&mut self, dt: f32, input: &Input, play: &mut Play) -> Controls {
        self.notice = self.notice.take().map(|(text, left)| (text, left - dt)).filter(|(_, left)| *left > 0.0);
        self.restart = if input.held(Action::StartOver) { self.restart + dt } else { 0.0 };
        self.crouched = self.crouched.map(|held| held + dt);

        let mut controls = Controls {
            right: input.axis(Action::Right, Action::Left),
            forward: input.axis(Action::Forward, Action::Back),
            climb: input.axis(Action::Jump, Action::Crouch),
            jump: input.held(Action::Jump) || std::mem::take(&mut self.jump_tapped),
            sprint: input.held(Action::Sprint),
            stroll: input.held(Action::Crouch),
        };
        let moving = controls.right != 0.0 || controls.forward != 0.0;
        // Standing still, `stroll` winds up a leap; only the held key does that.
        controls.stroll |= self.walking && moving;
        if controls.jump {
            self.crouched = None;
        }
        self.perform(dt, &mut controls, play);
        let tapped = std::mem::take(&mut self.work_tapped);
        self.work([input.held(Action::Strike) || tapped[0], input.held(Action::Throw) || tapped[1]], play);

        self.dash_due -= dt;
        if self.dash_due > 0.0 && play.dash(&controls) {
            self.dash_due = 0.0;
        }
        self.gliding &= !matches!(play.player.gait, Gait::Ground | Gait::Swim) && !play.player.flying;
        controls.jump |= self.gliding;
        if self.sword_out && !play.drinking() && !play.aboard() {
            play.hero.hold_sword();
        }
        controls
    }

    /// Keeps the tool in her hands at work, or stops it.
    fn work(&mut self, wanted: [bool; 2], play: &mut Play) {
        if wanted[0] != self.working[0] {
            play.use_tool(wanted[0]);
        }
        if wanted[1] != self.working[1] {
            play.alt_tool(wanted[1]);
        }
        self.working = wanted;
    }

    /// Nobody steers her any more.
    pub fn let_go(&mut self, play: &mut Play) {
        self.work([false; 2], play);
    }

    fn perform(&mut self, dt: f32, controls: &mut Controls, play: &mut Play) {
        let Some((stunt, t)) = self.stunt else { return };
        let due = |moment: f32| t <= moment && moment < t + dt;
        let done = match stunt {
            Stunt::Combination => {
                // A cut waits its turn, but only one can wait at a time.
                if [0.0, 0.15, 0.45].into_iter().any(due) {
                    play.slash(false);
                }
                t > 0.45
            }
            Stunt::DashStrike => {
                if due(0.0) {
                    play.slash(false);
                }
                if due(0.05) {
                    self.dash_due = DASH_BUFFER;
                }
                t > 0.05
            }
            Stunt::Leap => {
                let ready = play.player.charge >= 1.0;
                if ready {
                    controls.jump = true;
                } else {
                    *controls = Controls { stroll: true, ..Controls::default() };
                }
                ready || t > 3.0
            }
        };
        self.stunt = (!done).then_some((stunt, t + dt));
    }

    /// `R` has been held long enough.
    pub fn restarting(&mut self) -> bool {
        let due = self.restart > HOLD_TO_RESTART;
        if due {
            *self = Self { behind: self.behind, restart: f32::NEG_INFINITY, ..Self::default() };
        }
        due
    }

    /// One line for the player: news, or what could be done here.
    pub fn hint(&self, play: &Play, world: &World) -> Option<String> {
        if self.restart > 0.1 {
            return Some(format!("Keep holding {} to start over", key_name(Action::StartOver)));
        }
        if let Some((text, _)) = &self.notice {
            return Some(text.clone());
        }
        usable(play, world)
            .map(|thing| format!("{}: {}", key_name(Action::Use), thing.name()))
            .or_else(|| play.tools.hint(&play.player).map(|text| calm(&text)))
    }
}

/// A line in capitals as an ordinary sentence.
fn calm(text: &str) -> String {
    let mut text = text.to_lowercase();
    if let Some(first) = text.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    text
}

/// What `E` does here. New things to use join this list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Usable {
    Tea,
    GetUp,
    Boat,
    Ashore,
}

pub fn usable(play: &Play, world: &World) -> Option<Usable> {
    if play.drinking() {
        Some(Usable::GetUp)
    } else if play.aboard() {
        Some(Usable::Ashore)
    } else if play.boat.is_some_and(|boat| boat.within_reach(&play.player)) {
        Some(Usable::Boat)
    } else if play.near_tea(world) {
        Some(Usable::Tea)
    } else {
        None
    }
}

impl Usable {
    fn name(self) -> &'static str {
        match self {
            Self::Tea => "take tea",
            Self::GetUp => "get up",
            Self::Boat => "get into the boat",
            Self::Ashore => "get out",
        }
    }

    fn employ(self, play: &mut Play, world: &World) {
        match self {
            Self::Tea | Self::GetUp => play.take_tea(world),
            Self::Boat | Self::Ashore => {
                play.use_boat(world);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::implicit::Vec3;
    use crate::world::player::{Follow, Player};
    use crate::world::sandbox::Script;
    use crate::world::scenes::Scene;
    use crate::world::terrain::Terrain;
    use crate::world::tree::Species;
    use std::sync::OnceLock;

    const STEP: f32 = 1.0 / 60.0;

    /// Someone at the keyboard, on an open plain.
    struct Desk {
        world: &'static World,
        play: Play,
        pilot: Pilot,
        input: Input,
    }

    impl Desk {
        fn new() -> Self {
            static PLAIN: OnceLock<World> = OnceLock::new();
            let world = PLAIN.get_or_init(|| {
                let mut world = World::build(&Scene::Specimen(Species::Bush), 7).unwrap();
                world.terrain = Terrain::flat(64, 2048.0, 5.0);
                world
            });
            let mut play = Play::new(world);
            play.player = Player::new(Vec3::new(0.0, 5.0, 300.0), 0.0);
            play.follow = Follow::new(&play.player, 0.0, 1.0);
            let mut desk = Self { world, play, pilot: Pilot::default(), input: Input::default() };
            desk.wait(0.3);
            desk
        }

        fn frame(&mut self) {
            let controls = self.pilot.drive(STEP, &self.input, &mut self.play);
            self.play.update(STEP, &controls, self.world);
        }

        fn wait(&mut self, seconds: f32) {
            for _ in 0..(seconds / STEP).round() as usize {
                self.frame();
            }
        }

        fn down(&mut self, key: Scancode) {
            if let Some(action) = self.input.press(Key(key)) {
                self.pilot.tap(action, &mut self.play, self.world);
            }
        }

        fn up(&mut self, key: Scancode) {
            if let Some(action) = self.input.release(Key(key)) {
                self.pilot.release(action, &self.play);
            }
        }

        fn tap(&mut self, key: Scancode) {
            self.down(key);
            self.wait(0.05);
            self.up(key);
        }

        /// Seconds until something is true.
        fn until(&mut self, limit: f32, mut test: impl FnMut(&Play) -> bool) -> f32 {
            let mut t = 0.0;
            while !test(&self.play) {
                assert!(t < limit, "still waiting after {limit} s");
                self.frame();
                t += STEP;
            }
            t
        }

        fn height(&self) -> f32 {
            self.play.player.position.y - 5.0
        }
    }

    #[test]
    fn every_key_does_one_thing_and_every_action_is_explained_once() {
        let presses: Vec<_> = BINDINGS.iter().flat_map(|binding| binding.keys.iter().chain(binding.desktop)).collect();
        for (index, press) in presses.iter().enumerate() {
            assert!(!presses[..index].contains(press), "{press:?} is bound twice");
        }
        for binding in BINDINGS {
            assert_eq!(BINDINGS.iter().filter(|other| other.action == binding.action).count(), 1, "{:?}", binding.action);
            let explained = TOPICS.iter().flat_map(|topic| topic.actions).filter(|action| **action == binding.action).count();
            assert_eq!(explained, 1, "{:?}", binding.action);
        }
        for topic in TOPICS {
            assert!(topic.actions.iter().all(|action| binding(*action).is_some()), "{}", topic.brief);
            assert!(topic.brief.len() <= BRIEF && topic.keys().len() <= KEYS, "{} {}", topic.keys(), topic.brief);
        }
    }

    /// Ctrl+W, S, D, T, N and Q, Alt+F4, F5, F11, F12 and Backspace belong to
    /// the browser. While Ctrl or Alt is a control, any letter makes such a pair.
    #[test]
    fn no_action_needs_a_key_a_browser_keeps() {
        use Scancode::*;
        let modifiers = [LCtrl, RCtrl, LAlt, RAlt, LGui, RGui];
        let taken = [F5, F11, F12, Backspace, CapsLock, PrintScreen];
        for binding in BINDINGS {
            assert!(!binding.keys.is_empty(), "{:?} has no key in a browser", binding.action);
            for press in binding.keys {
                assert!(!matches!(press, Key(key) if modifiers.contains(key) || taken.contains(key)), "{:?} on {press:?}", binding.action);
            }
            for press in binding.desktop {
                assert!(!matches!(press, Key(key) if taken.contains(key)), "{:?} on {press:?}", binding.action);
            }
        }
    }

    #[test]
    fn the_guide_lists_these_very_keys() {
        let guide = include_str!("../../WORLD.md");
        assert!(guide.contains(markdown().trim_end()), "Replace the key tables in WORLD.md with:\n\n{}", markdown());
    }

    #[test]
    fn a_key_stays_held_until_released_or_cleared() {
        let mut input = Input::default();
        assert_eq!(input.press(Key(Scancode::W)), Some(Action::Forward));
        assert_eq!(input.press(Key(Scancode::W)), None, "a repeat is no new press");
        input.press(Key(Scancode::Up));
        assert_eq!(input.release(Key(Scancode::W)), None, "the arrow is still down");
        assert!(input.held(Action::Forward));
        input.clear();
        assert!(!input.held(Action::Forward));
        assert_eq!(input.axis(Action::Forward, Action::Back), 0.0);
    }

    #[test]
    fn the_mouse_can_be_inverted_and_slowed() {
        let plain = Mousing::default().turn(10, -10, 1.0);
        assert!(plain.0 > 0.0 && plain.1 > 0.0);
        let other = Mousing { speed: 0.5, inverted: true }.turn(10, -10, 1.0);
        assert_eq!(other, (plain.0 * 0.5, plain.1 * -0.5));
    }

    /// The numbers behind "responsive".
    #[test]
    fn she_starts_stops_and_turns_quickly() {
        let mut desk = Desk::new();
        desk.down(Scancode::W);
        let start = desk.until(1.0, |play| play.player.speed() > 0.9 * 6.2);
        desk.wait(1.0);
        let top = desk.play.player.speed();
        // Turning back on the spot.
        desk.up(Scancode::W);
        desk.down(Scancode::S);
        let reverse = desk.until(1.0, |play| play.player.velocity.z > 0.9 * 6.2);
        desk.wait(1.0);
        // A quarter turn.
        desk.up(Scancode::S);
        desk.down(Scancode::D);
        let quarter = desk.until(1.0, |play| (play.player.heading - std::f32::consts::FRAC_PI_2).abs() < 0.2);
        desk.wait(1.0);
        desk.up(Scancode::D);
        let from = desk.play.player.position;
        let stop = desk.until(1.0, |play| play.player.speed() < 0.3);
        let slid = (desk.play.player.position - from).length();
        println!("start {start:.2} s to 90% of {top:.1} m/s; reverse {reverse:.2} s; quarter turn {quarter:.2} s; stop {stop:.2} s, {slid:.2} m");
        assert!((top - 6.2).abs() < 0.2);
        assert!(start < 0.25, "{start}");
        assert!(reverse < 0.3, "{reverse}");
        assert!(quarter < 0.25, "{quarter}");
        assert!(stop < 0.3 && slid < 0.6, "{stop} s, {slid} m");
    }

    #[test]
    fn shift_builds_from_a_sprint_to_a_surge() {
        let mut desk = Desk::new();
        desk.down(Scancode::LShift);
        desk.down(Scancode::W);
        let sprint = desk.until(1.0, |play| play.player.speed() > 10.0);
        let surge = desk.until(4.0, |play| play.player.speed() > 34.0);
        desk.up(Scancode::W);
        desk.up(Scancode::LShift);
        let from = desk.play.player.position;
        desk.until(1.5, |play| play.player.speed() < 0.3);
        let slid = (desk.play.player.position - from).length();
        println!("sprint after {sprint:.2} s, surge after {surge:.2} s more, stops in {slid:.1} m");
        assert!(sprint < 0.6 && surge < 3.0 && slid < 4.0, "{sprint} {surge} {slid}");
    }

    #[test]
    fn a_jump_pressed_a_little_early_or_late_still_counts() {
        // Early: just before landing.
        let mut desk = Desk::new();
        desk.tap(Scancode::Space);
        desk.until(1.0, |play| play.player.velocity.y < -5.5);
        assert!(desk.height() > 0.2, "{}", desk.height());
        desk.tap(Scancode::Space);
        let highest = (0..30).map(|_| { desk.frame(); desk.height() }).fold(0.0, f32::max);
        assert!(highest > 1.0, "{highest}");
        // Much too early does not count.
        let mut desk = Desk::new();
        desk.tap(Scancode::Space);
        desk.wait(0.15);
        desk.tap(Scancode::Space);
        desk.until(1.5, |play| play.player.gait == Gait::Ground);
        desk.wait(0.3);
        assert_eq!(desk.play.player.gait, Gait::Ground);
        // Late: just after running over an edge.
        let mut desk = Desk::new();
        desk.play.player.position.y += 3.0;
        desk.down(Scancode::Space);
        desk.frame();
        assert!(desk.play.player.velocity.y > 5.0, "{:?}", desk.play.player.velocity);
    }

    /// Shorter than a frame: pressed and released before anyone looked.
    #[test]
    fn a_very_short_tap_is_not_lost() {
        let mut desk = Desk::new();
        desk.down(Scancode::Space);
        desk.up(Scancode::Space);
        desk.wait(0.2);
        assert!(desk.height() > 0.5, "{}", desk.height());
    }

    #[test]
    fn a_dash_asked_for_too_soon_follows_as_soon_as_it_can() {
        let mut desk = Desk::new();
        desk.tap(Scancode::Q);
        desk.wait(0.3);
        assert!(!desk.play.player.dashing());
        desk.tap(Scancode::Q);
        desk.until(0.2, |play| play.player.dashing());
    }

    #[test]
    fn a_tap_of_the_crouch_key_walks_and_holding_it_winds_up() {
        let mut desk = Desk::new();
        desk.tap(Scancode::C);
        desk.down(Scancode::W);
        desk.wait(1.0);
        assert!((desk.play.player.speed() - 2.3).abs() < 0.2, "{}", desk.play.player.speed());
        desk.up(Scancode::W);
        desk.wait(1.0);
        assert_eq!(desk.play.player.charge, 0.0, "walking is no winding up");
        desk.down(Scancode::W);
        desk.down(Scancode::LShift);
        desk.up(Scancode::LShift);
        desk.wait(1.0);
        assert!(desk.play.player.speed() > 6.0, "a sprint ends the walk");
        desk.up(Scancode::W);
        desk.wait(0.5);
        desk.down(Scancode::C);
        desk.wait(1.0);
        assert!(desk.play.player.charge >= 1.0);
        desk.down(Scancode::Space);
        desk.wait(0.1);
        desk.up(Scancode::Space);
        desk.up(Scancode::C);
        assert!(!desk.pilot.walking, "that was no tap");
        desk.wait(1.0);
        assert!(desk.height() > 20.0, "{}", desk.height());
    }

    #[test]
    fn the_number_row_does_what_it_says() {
        // 1: the blade stays out, then goes back.
        let mut desk = Desk::new();
        desk.tap(Scancode::Num1);
        desk.wait(8.0);
        assert!(desk.play.hero.sword_drawn());
        desk.tap(Scancode::Num1);
        desk.wait(0.1);
        assert!(!desk.play.hero.sword_drawn());
        // 4: farther than a run, with a cut.
        let from = desk.play.player.position;
        desk.tap(Scancode::Num4);
        desk.wait(0.4);
        assert!((desk.play.player.position - from).length() > 8.0 && desk.play.hero.sword_drawn());
        // 0: away with it.
        desk.wait(1.0);
        desk.tap(Scancode::Num0);
        assert!(!desk.play.hero.sword_drawn());
        // 5, even while running: a leap, and 6 glides down from it.
        desk.down(Scancode::W);
        desk.wait(0.5);
        desk.tap(Scancode::Num5);
        desk.wait(2.0);
        assert!(desk.height() > 20.0, "{}", desk.height());
        desk.until(3.0, |play| play.player.velocity.y < -1.0);
        desk.tap(Scancode::Num6);
        desk.wait(1.0);
        assert_eq!(desk.play.player.gait, Gait::Glide);
        desk.tap(Scancode::Num6);
        desk.wait(0.3);
        assert_eq!(desk.play.player.gait, Gait::Air);
        desk.until(5.0, |play| play.player.gait == Gait::Ground);
        // 6 on the ground takes off.
        desk.tap(Scancode::Num6);
        desk.wait(0.5);
        assert_eq!(desk.play.player.gait, Gait::Fly);
    }

    #[test]
    fn spade_and_bucket_work_with_the_mouse_buttons() {
        let world = crate::world::places::tests::island();
        let mut play = Play::new(world);
        let mut pilot = Pilot::default();
        let mut input = Input::default();
        pilot.tap(Action::Slot(8), &mut play, world);
        assert!(play.tool().is_none());
        assert_eq!(pilot.hint(&play, world).unwrap(), "The spade and bucket are by the boat");
        let mut play = Play::new(world);
        let tools = world.kit.as_ref().unwrap().waiting.0;
        assert!((tools - play.boat.unwrap().position).length() < 5.0, "they are said to be by the boat");
        // Beside the tools, they come along; the hint says so in plain words.
        Script::of("dig", &mut play, world, false);
        assert!(pilot.hint(&play, world).unwrap().starts_with("Press 8"), "{:?}", pilot.hint(&play, world));
        pilot.tap(Action::Slot(8), &mut play, world);
        assert_eq!(play.tool(), Some(Tool::Spade));
        assert!(pilot.hint(&play, world).unwrap().starts_with("Left: dig"));
        play.follow.pitch = -0.9;
        let run = |pilot: &mut Pilot, play: &mut Play, input: &Input, seconds: f32| {
            for _ in 0..(seconds / STEP) as usize {
                let controls = pilot.drive(STEP, input, play);
                play.update(STEP, &controls, world);
            }
        };
        // The left button digs instead of cutting, even at the shortest tap.
        pilot.tap(Action::Strike, &mut play, world);
        run(&mut pilot, &mut play, &input, 0.1);
        assert!(play.tools.busy() && !play.hero.sword_drawn());
        run(&mut pilot, &mut play, &input, 3.0);
        assert!(!play.tools.busy(), "it stops by itself");
        // Held, it goes on; not once the keyboard is gone.
        let left = Press::Mouse(sdl2::mouse::MouseButton::Left);
        input.press(left);
        run(&mut pilot, &mut play, &input, 4.0);
        assert!(play.tools.busy());
        input.clear();
        run(&mut pilot, &mut play, &input, 3.0);
        assert!(!play.tools.busy());
        pilot.tap(Action::Slot(9), &mut play, world);
        assert_eq!(play.tool(), Some(Tool::Bucket));
        // The sword leaves them where she stands.
        pilot.tap(Action::Slot(1), &mut play, world);
        run(&mut pilot, &mut play, &input, 0.1);
        assert!(play.tool().is_none() && play.hero.sword_drawn());
        play.restart(world);
    }

    #[test]
    fn the_boat_is_boarded_and_left_with_e() {
        let world = crate::world::places::tests::island();
        let mut play = Play::new(world);
        let boat = play.boat.unwrap();
        let beside = boat.position + Vec3::new(boat.heading.cos(), 0.0, boat.heading.sin()) * 1.2;
        let pilot = &mut Pilot::default();
        play.put(beside, 0.0, world);
        assert_eq!(pilot.hint(&play, world).unwrap(), "E: get into the boat");
        pilot.tap(Action::Use, &mut play, world);
        for _ in 0..240 {
            play.update(STEP, &Controls::default(), world);
        }
        assert!(play.aboard());
        assert_eq!(pilot.hint(&play, world).unwrap(), "E: get out");
        // No cuts, leaps or dashes in there.
        for slot in [1, 2, 3, 4, 5, 6, 8, 9] {
            pilot.tap(Action::Slot(slot), &mut play, world);
            for _ in 0..30 {
                let controls = pilot.drive(STEP, &Input::default(), &mut play);
                play.update(STEP, &controls, world);
            }
        }
        assert!(play.aboard() && !play.player.flying && !play.hero.sword_drawn());
        pilot.tap(Action::Use, &mut play, world);
        for _ in 0..240 {
            play.update(STEP, &Controls::default(), world);
        }
        assert!(!play.aboard());
        // Going elsewhere leaves it behind too.
        play.put(beside, 0.0, world);
        pilot.tap(Action::Use, &mut play, world);
        play.put(world.start.0, 0.0, world);
        play.update(STEP, &Controls::default(), world);
        assert!(!play.aboard() && (play.player.position - world.start.0).length() < 1.0);
    }

    #[test]
    fn a_leap_under_way_can_be_called_off() {
        let mut desk = Desk::new();
        desk.tap(Scancode::Num5);
        desk.wait(0.4);
        desk.tap(Scancode::Q);
        desk.wait(2.0);
        assert!(desk.height() < 0.1);
    }

    #[test]
    fn starting_over_takes_a_long_press() {
        let mut desk = Desk::new();
        desk.down(Scancode::R);
        desk.wait(0.5);
        assert!(!desk.pilot.restarting());
        assert!(desk.pilot.hint(&desk.play, desk.world).unwrap().contains("Keep holding"));
        desk.wait(0.5);
        assert!(desk.pilot.restarting());
        desk.wait(2.0);
        assert!(!desk.pilot.restarting(), "once per press");
        desk.up(Scancode::R);
        desk.tap(Scancode::R);
        desk.wait(2.0);
        assert!(!desk.pilot.restarting());
    }

    #[test]
    fn tea_is_offered_where_it_is_served() {
        let world = crate::world::places::tests::island();
        let mut play = Play::new(world);
        let mut pilot = Pilot::default();
        pilot.tap(Action::Slot(7), &mut play, world);
        let hint = pilot.hint(&play, world).unwrap();
        if !play.drinking() {
            assert!(hint.contains("umbrella"), "{hint}");
        }
        play.restart(world);
        play.player.position = world.tea.unwrap().seat;
        let mut pilot = Pilot::default();
        assert_eq!(pilot.hint(&play, world).unwrap(), "E: take tea");
        pilot.tap(Action::Use, &mut play, world);
        assert!(play.drinking());
        assert_eq!(pilot.hint(&play, world).unwrap(), "E: get up");
    }
}
