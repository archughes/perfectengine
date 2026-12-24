//! The console behind the ` key: a line of text, what it means, and doing it.
//!
//! [`parse`] turns text into [`Command`]s and knows nothing about the world;
//! [`Stage::run`] carries them out and answers in plain words; [`Console`] is
//! the line being typed. None of them knows about windows, so `console="..."`
//! runs the same commands for pictures. To add a command, add it to
//! [`COMMANDS`], [`Command`], [`parse_one`] and [`Stage::run`].

use super::collide::Colliders;
use super::overlay::{Sheet, ADVANCE, ALERT, BAR, KEY, LINE, PAPER, PLAIN, QUIET, TITLE};
use super::places::{self, Place};
use super::play::Play;
use super::renderer::{Environment, OVERLAY_SIZE};
use super::settings::{Choice, PRESETS};
use super::scatter::Instance;
use super::scenes::World;
use super::terrain::Terrain;
use super::tree::Species;
use crate::geometry::implicit::Vec3;

pub struct Spec {
    pub name: &'static str,
    pub example: &'static str,
    pub about: &'static str,
    /// More of it, for `help NAME`.
    pub more: &'static str,
}

const fn spec(name: &'static str, example: &'static str, about: &'static str, more: &'static str) -> Spec {
    Spec { name, example, about, more }
}

pub const COMMANDS: &[Spec] = &[
    spec("time", "time 18:30", "set the time of day", "time 7, time 18:30, or time dawn, morning, noon, golden, dusk, night. Golden is the hour before sunset, when the light is warm."),
    spec("season", "season autumn", "set the season", "season spring, summer, autumn or winter. In between: 0 is summer, 1 autumn, 2 winter, 3 spring, so season 0.5 is late summer."),
    spec("weather", "weather storm", "clouds, wind and mist together", "weather clear, cloudy, overcast or storm."),
    spec("wind", "wind 1.2", "set the wind", "0 is still, 0.5 a breeze, 1 strong, 2 a gale."),
    spec("tide", "tide low", "set the height of the sea", "tide low, high or auto (it follows the hour), or metres from -1 to 1: tide 0.3."),
    spec("go", "go beach", "go somewhere", "go NAME takes you to a place; go alone lists them. go X Y Z takes you to a point, and go X Z to the ground there."),
    spec("spawn", "spawn deer", "bring something here", "spawn NAME puts it in front of you; spawn alone lists what there is. spawn crab 5 brings five."),
    spec("look", "look", "what is near", "look lists the nearest things and says where you are."),
    spec("detail", "detail low", "faster, or finer", "detail minimum, low, medium, high or ultra. detail 1.5 sets the size of surfels in pixels: larger is faster."),
    spec("slowmo", "slowmo 0.25", "slow motion", "slowmo 0.25 is a quarter of the speed; slowmo off is normal; up to 4 is faster."),
    spec("fly", "fly", "fly, or stop flying", "The same as the F key. Space goes up, C goes down."),
    spec("mend", "mend", "make everything whole again", "Puts back all that was cut, and all animals. You stay where you are. heal does the same."),
    spec("shot", "shot sunset", "save a picture", "shot NAME saves NAME.png in the folder the game was started from. The console is not in it."),
    spec("reset", "reset", "start over", "Back to the start: place, time, weather, and everything whole."),
    spec("help", "help weather", "this list, or more on one", "help lists the commands; help NAME says more about one."),
];

const ALIASES: [(&str, &str); 6] = [("heal", "mend"), ("tp", "go"), ("hour", "time"), ("slow", "slowmo"), ("screenshot", "shot"), ("?", "help")];

const HOURS: [(&str, f32); 6] = [("dawn", 5.9), ("morning", 8.5), ("noon", 12.0), ("golden", 17.2), ("dusk", 18.4), ("night", 22.5)];
const SEASONS: [&str; 4] = ["summer", "autumn", "winter", "spring"];
const TIDES: [(&str, Option<f32>); 3] = [("low", Some(-0.45)), ("high", Some(0.45)), ("auto", None)];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weather {
    Clear,
    Cloudy,
    Overcast,
    Storm,
}

impl Weather {
    pub const ALL: [(&'static str, Self); 4] =
        [("clear", Self::Clear), ("cloudy", Self::Cloudy), ("overcast", Self::Overcast), ("storm", Self::Storm)];

    /// The only place that says what a kind of weather consists of.
    pub fn set(self, environment: &mut Environment) {
        let (cloudiness, wind, fog) = match self {
            Self::Clear => (0.12, 0.3, 0.001),
            Self::Cloudy => (0.6, 0.45, 0.0014),
            Self::Overcast => (0.92, 0.55, 0.0032),
            Self::Storm => (1.0, 1.6, 0.0048),
        };
        (environment.cloudiness, environment.wind, environment.fog) = (cloudiness, wind, fog);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Goal {
    Named(String),
    Point(f32, Option<f32>, f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fineness {
    Level(&'static str),
    Surfels(f32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// A command by itself: say how things are, and what it accepts.
    Show(&'static str),
    Help(Option<&'static str>),
    Time(f32),
    Season(f32),
    Weather(Weather),
    Wind(f32),
    Tide(Option<f32>),
    Go(Goal),
    Spawn(String, usize),
    Look,
    Detail(Fineness),
    Slowmo(f32),
    Fly,
    Mend,
    Shot(Option<String>),
    Reset,
}

/// Reads one or more commands separated by semicolons.
pub fn parse(text: &str) -> Result<Vec<Command>, String> {
    text.split(';').map(str::trim).filter(|part| !part.is_empty()).map(parse_one).collect()
}

fn command_name(word: &str) -> Result<&'static str, String> {
    let word = ALIASES.iter().find(|(alias, _)| *alias == word).map_or(word, |(_, name)| name);
    COMMANDS.iter().map(|spec| spec.name).find(|name| *name == word).ok_or_else(|| {
        let known = COMMANDS.iter().map(|spec| spec.name).chain(ALIASES.iter().map(|(alias, _)| *alias));
        unknown("command", word, known, "Type help for the list.")
    })
}

/// "There is no ...", with the closest thing there is.
fn unknown<'a>(what: &str, word: &str, known: impl IntoIterator<Item = &'a str>, otherwise: &str) -> String {
    match closest(word, known) {
        Some(near) => format!("No {what} '{word}'. Did you mean '{near}'?"),
        None => format!("No {what} '{word}'. {otherwise}"),
    }
}

fn closest<'a>(word: &str, known: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let limit = (word.chars().count() / 2).clamp(1, 3);
    known
        .into_iter()
        .map(|name| (if word.len() > 1 && name.starts_with(word) { 0 } else { edits(word, name) }, name))
        .filter(|(distance, _)| *distance <= limit)
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, name)| name)
}

/// Letters to add, drop, change or swap to get from one word to the other.
fn edits(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut table = vec![vec![0; b.len() + 1]; a.len() + 1];
    for i in 0..=a.len() {
        for j in 0..=b.len() {
            table[i][j] = if i == 0 || j == 0 {
                i + j
            } else {
                let mut best = (table[i - 1][j - 1] + usize::from(a[i - 1] != b[j - 1])).min(table[i - 1][j] + 1).min(table[i][j - 1] + 1);
                if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                    best = best.min(table[i - 2][j - 2] + 1);
                }
                best
            };
        }
    }
    table[a.len()][b.len()]
}

fn parse_one(text: &str) -> Result<Command, String> {
    let lower = text.to_lowercase();
    let mut words = lower.split_whitespace();
    let name = command_name(words.next().unwrap_or(""))?;
    let words: Vec<&str> = words.collect();
    let example = COMMANDS.iter().find(|spec| spec.name == name).map_or("", |spec| spec.example);
    let number = |text: &str, low: f32, high: f32| {
        let value = text.parse::<f32>().ok().filter(|value| value.is_finite()).ok_or_else(|| format!("'{text}' is no number. Example: {example}"))?;
        if (low..=high).contains(&value) { Ok(value) } else { Err(format!("{name} goes from {low} to {high}.")) }
    };
    // Is it a number at all, or a misspelt name?
    let numeric = |text: &str| text.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c));
    let one = |allowed: usize| if words.len() > allowed { Err(format!("Too many words. Example: {example}")) } else { Ok(()) };
    if name != "spawn" && name != "go" {
        one(1)?;
    }
    let Some(&first) = words.first() else {
        return Ok(match name {
            "help" => Command::Help(None),
            "look" => Command::Look,
            "fly" => Command::Fly,
            "mend" => Command::Mend,
            "shot" => Command::Shot(None),
            "reset" => Command::Reset,
            _ => Command::Show(name),
        });
    };
    match name {
        "help" => Ok(Command::Help(Some(command_name(first)?))),
        "time" => {
            if let Some((_, hour)) = HOURS.iter().find(|(name, _)| *name == first) {
                return Ok(Command::Time(*hour));
            }
            if !numeric(first) {
                return Err(unknown("time", first, HOURS.map(|hour| hour.0), &format!("Example: {example}")));
            }
            match first.split_once(':') {
                Some((hours, minutes)) => {
                    let (hours, minutes) = (hours.parse::<u32>().ok(), minutes.parse::<u32>().ok());
                    match (hours, minutes) {
                        (Some(hours @ 0..=24), Some(minutes @ 0..=59)) => Ok(Command::Time((hours as f32 + minutes as f32 / 60.0) % 24.0)),
                        _ => Err(format!("'{first}' is no time of day. Example: {example}")),
                    }
                }
                None => number(first, 0.0, 24.0).map(|hour| Command::Time(hour % 24.0)),
            }
        }
        "season" => {
            if let Some(index) = SEASONS.iter().position(|season| *season == first || *season == "autumn" && first == "fall") {
                return Ok(Command::Season(index as f32));
            }
            if !numeric(first) {
                return Err(unknown("season", first, SEASONS, &format!("Example: {example}")));
            }
            number(first, 0.0, 4.0).map(|season| Command::Season(season % 4.0))
        }
        "weather" => match Weather::ALL.iter().find(|(name, _)| *name == first) {
            Some((_, weather)) => Ok(Command::Weather(*weather)),
            None => Err(unknown("weather", first, Weather::ALL.map(|weather| weather.0), "There is clear, cloudy, overcast and storm.")),
        },
        "wind" => number(first, 0.0, 2.0).map(Command::Wind),
        "tide" => match TIDES.iter().find(|(name, _)| *name == first) {
            Some((_, tide)) => Ok(Command::Tide(*tide)),
            None if !numeric(first) => Err(unknown("tide", first, TIDES.map(|tide| tide.0), "There is low, high and auto.")),
            None => number(first, -1.0, 1.0).map(|tide| Command::Tide(Some(tide))),
        },
        "go" if numeric(first) => {
            let numbers: Vec<f32> = words.iter().flat_map(|word| word.split(',')).filter(|word| !word.is_empty())
                .map(|word| number(word, -4000.0, 4000.0)).collect::<Result<_, _>>()?;
            match numbers[..] {
                [x, z] => Ok(Command::Go(Goal::Point(x, None, z))),
                [x, y, z] => Ok(Command::Go(Goal::Point(x, Some(y), z))),
                _ => Err("A point is X Y Z, or X Z. Example: go 20 -35".to_owned()),
            }
        }
        "go" => Ok(Command::Go(Goal::Named(words.join(" ")))),
        "spawn" => {
            let (count, names) = match words.split_last() {
                Some((last, names)) if !names.is_empty() && numeric(last) => (number(last, 1.0, 8.0)? as usize, names),
                _ => (1, &words[..]),
            };
            Ok(Command::Spawn(names.join(" "), count))
        }
        "detail" => match PRESETS.into_iter().find(|name| *name == first) {
            Some(level) => Ok(Command::Detail(Fineness::Level(level))),
            None if !numeric(first) => Err(unknown("detail", first, PRESETS, "There is minimum, low, medium, high and ultra.")),
            None => number(first, 0.4, 8.0).map(|size| Command::Detail(Fineness::Surfels(size))),
        },
        "slowmo" if ["off", "stop", "no"].contains(&first) => Ok(Command::Slowmo(1.0)),
        "slowmo" if ["on", "yes"].contains(&first) => Ok(Command::Slowmo(0.25)),
        "slowmo" => number(first, 0.02, 4.0).map(Command::Slowmo),
        "shot" => {
            // The name becomes a file, so nothing that leads elsewhere.
            let name = text.split_whitespace().nth(1).unwrap_or("").trim_end_matches(".png");
            if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c)) {
                Ok(Command::Shot(Some(name.to_owned())))
            } else {
                Err(format!("A picture's name has letters, digits, - and _ only. Example: {example}"))
            }
        }
        _ => Err(format!("{name} stands alone: just type {name}.")),
    }
}

/// What only the window can do, or must know about.
#[derive(Clone, Debug, PartialEq)]
pub enum Errand {
    Shot(Option<String>),
    /// She is somewhere else now.
    Moved,
    /// Everything is as it was at first.
    Restarted,
}

/// Everything commands act on.
pub struct Stage<'a> {
    pub world: &'a World,
    pub play: &'a mut Play,
    pub places: &'a [Place],
    pub environment: &'a mut Environment,
    /// What `reset` goes back to.
    pub original: &'a Environment,
    pub choice: &'a mut Choice,
    /// Speed of time: 1 is normal.
    pub pace: &'a mut f32,
    pub errands: Vec<Errand>,
}

pub fn clock(hour: f32) -> String {
    let minutes = (hour.rem_euclid(24.0) * 60.0).round() as u32 % (24 * 60);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

pub fn season_name(season: f32) -> &'static str {
    SEASONS[(season + 0.5).rem_euclid(4.0) as usize % 4]
}

fn an(name: &str) -> String {
    format!("{} {name}", if name.starts_with(['a', 'e', 'i', 'o', 'u']) { "an" } else { "a" })
}

impl Stage<'_> {
    /// Reads and carries out a line. Later commands still run if one fails.
    pub fn enter(&mut self, text: &str) -> Vec<(String, bool)> {
        let mut out = Vec::new();
        for part in text.split(';').map(str::trim).filter(|part| !part.is_empty()) {
            match parse_one(part).and_then(|command| self.run(&command)) {
                Ok(lines) => out.extend(lines.into_iter().map(|line| (line, true))),
                Err(error) => out.push((error, false)),
            }
        }
        out
    }

    pub fn run(&mut self, command: &Command) -> Result<Vec<String>, String> {
        let say = |text: String| Ok(vec![text]);
        match command {
            Command::Help(None) => {
                let mut lines: Vec<String> = COMMANDS.iter().map(|spec| format!("{:<16}{}", spec.example, spec.about)).collect();
                lines.push("Several at once: time dusk; weather storm; go beach".to_owned());
                Ok(lines)
            }
            Command::Help(Some(name)) => {
                let spec = COMMANDS.iter().find(|spec| spec.name == *name).ok_or("Type help for the list.")?;
                Ok(vec![format!("{}: {}. Example: {}", spec.name, spec.about, spec.example), spec.more.to_owned()])
            }
            Command::Show(name) => say(self.show(name)),
            Command::Time(hour) => {
                self.environment.hour = *hour;
                say(format!("It is {}.", clock(*hour)))
            }
            Command::Season(season) => {
                self.environment.season = *season;
                say(format!("It is {}.", season_name(*season)))
            }
            Command::Weather(weather) => {
                weather.set(self.environment);
                say(format!("The weather is {}.", Weather::ALL.iter().find(|(_, other)| other == weather).map_or("", |(name, _)| name)))
            }
            Command::Wind(wind) => {
                self.environment.wind = *wind;
                say(format!("The wind is {wind}."))
            }
            Command::Tide(tide) => {
                self.environment.tide = *tide;
                say(self.show("tide"))
            }
            Command::Go(goal) => self.go(goal),
            Command::Spawn(name, count) => self.spawn(name, *count),
            Command::Look => {
                let (at, yaw) = (self.play.player.position, self.play.follow.yaw);
                let mut lines = vec![format!(
                    "You are at {:.0} {:.0} {:.0}. It is {}, {}.",
                    at.x, at.y, at.z, clock(self.environment.hour), season_name(self.environment.season)
                )];
                let near = places::nearest(self.world, self.play, at, 6);
                lines.extend(near.iter().map(|(name, place, distance)| format!("{name}, {distance:.0} m {}", places::bearing(at, yaw, *place))));
                if near.is_empty() {
                    lines.push("Nothing is near.".to_owned());
                }
                Ok(lines)
            }
            Command::Detail(fineness) => {
                match fineness {
                    Fineness::Level(level) => {
                        self.choice.set("preset", level)?;
                    }
                    Fineness::Surfels(size) => self.choice.quality.lod_pixels = *size,
                }
                say(self.show("detail"))
            }
            Command::Slowmo(pace) => {
                *self.pace = *pace;
                say(self.show("slowmo"))
            }
            Command::Fly if self.play.drinking() => Err("Not while having tea.".to_owned()),
            Command::Fly => {
                self.play.player.toggle_flight();
                say(if self.play.player.flying { "You fly." } else { "You stop flying." }.to_owned())
            }
            Command::Mend => {
                self.play.mend(self.world);
                say("Everything is whole again.".to_owned())
            }
            Command::Shot(name) => {
                self.errands.push(Errand::Shot(name.clone()));
                Ok(Vec::new())
            }
            Command::Reset => {
                self.play.restart(self.world);
                (*self.environment, *self.pace) = (Environment { time: self.environment.time, ..*self.original }, 1.0);
                self.errands.extend([Errand::Restarted, Errand::Moved]);
                say("You are back at the start.".to_owned())
            }
        }
    }

    fn show(&self, name: &str) -> String {
        let environment = &self.environment;
        match name {
            "time" => format!("It is {}. Try time 18:30, or {}.", clock(environment.hour), HOURS.map(|hour| hour.0).join(", ")),
            "season" => format!("It is {}. There is {}.", season_name(environment.season), SEASONS.join(", ")),
            "weather" => format!(
                "Clouds {:.1}, wind {:.1}, mist {:.1}. There is {}.",
                environment.cloudiness, environment.wind, environment.fog * 1000.0, Weather::ALL.map(|weather| weather.0).join(", ")
            ),
            "wind" => format!("The wind is {:.1}. It goes from 0 to 2.", environment.wind),
            "tide" => format!("The sea is at {:+.2} m{}.", environment.sea_level(), if environment.tide.is_none() { " and follows the hour" } else { "" }),
            "detail" => {
                let adjusted = if self.choice.exact() { "" } else { ", adjusted" };
                format!("Detail is {}, surfels of {:.2} pixels{adjusted}.", self.choice.preset, self.choice.quality.lod_pixels)
            }
            "slowmo" if *self.pace == 1.0 => "Time runs normally. Try slowmo 0.25.".to_owned(),
            "slowmo" => format!("Time runs at {} of its speed. slowmo off ends it.", self.pace),
            "go" => format!("You can go to {}.", self.places.iter().map(|place| place.name.as_str()).collect::<Vec<_>>().join(", ")),
            "spawn" => format!("You can spawn {}.", spawnable(self.world).join(", ")),
            _ => "Type help for the list.".to_owned(),
        }
    }

    fn go(&mut self, goal: &Goal) -> Result<Vec<String>, String> {
        let terrain = &self.world.terrain;
        let (spot, heading, text) = match goal {
            Goal::Named(name) => {
                let known = || self.places.iter().map(|place| place.name.as_str());
                let place = self.places.iter().find(|place| place.name == *name).ok_or_else(|| unknown("place", name, known(), "Type go for the list."))?;
                // The boat may have been rowed away.
                let mut place = place.clone();
                if let Some(boat) = self.play.boat.filter(|_| name == "boat") {
                    place.at = boat.position;
                }
                let (spot, heading) = places::arrive(terrain, &self.play.sunder.colliders, self.environment.sea_level(), &place);
                (spot, heading, format!("You are at the {name}."))
            }
            Goal::Point(x, y, z) => {
                let half = terrain.size * 0.5 - 4.0;
                if x.abs() > half || z.abs() > half {
                    return Err(format!("That is off the map. It ends {half:.0} m from the middle."));
                }
                let spot = places::at(terrain, *x, *y, *z);
                (spot, self.play.follow.yaw, format!("You are at {:.0} {:.0} {:.0}.", spot.x, spot.y, spot.z))
            }
        };
        self.play.put(spot, heading, self.world);
        self.errands.push(Errand::Moved);
        Ok(vec![text])
    }

    fn spawn(&mut self, name: &str, count: usize) -> Result<Vec<String>, String> {
        let kinds = spawnable(self.world);
        if !kinds.iter().any(|kind| kind == name) {
            return Err(unknown("such thing", name, kinds.iter().map(String::as_str), "Type spawn for the list."));
        }
        let (from, yaw) = (self.play.player.position, self.play.follow.yaw);
        let terrain = &self.world.terrain;
        let sea = self.environment.sea_level();
        let mut taken: Vec<Vec3> = Vec::new();
        for index in 0..count {
            // Side by side, but not behind her back as the camera sees it.
            let aside = (index as f32 - (count - 1) as f32 * 0.5) * 0.3;
            let turn = yaw + if aside.abs() < 0.1 { 0.22 } else { aside };
            // Gulls fly and flotsam floats; the rest needs a place to stand.
            let dry = !matches!(name, "gull" | "flotsam");
            let mut ahead = |distance: f32| {
                let spot = footing(terrain, &self.play.sunder.colliders, from, turn, distance, dry.then_some(sea), &taken);
                taken.extend(spot);
                spot.ok_or("There is no open, dry ground in front of you.")
            };
            let done = match name {
                "crab" | "butterfly" => self.play.wildlife.summon(name, ahead(3.0)?, terrain, &self.play.sunder.colliders),
                // Any nearer and it would bolt at the sight of her.
                "deer" => self.play.wildlife.summon(name, ahead(17.0)?, terrain, &self.play.sunder.colliders),
                "gull" => self.play.wildlife.summon(name, ahead(10.0)?, terrain, &self.play.sunder.colliders),
                _ => {
                    let slot = self.world.assets.iter().find(|asset| asset.name == name).ok_or("That is not here.")?;
                    let reach = self.world.colliders.solid(slot.root).map_or(1.0, |shape| shape.bounds().0);
                    let place = ahead(reach + 2.2)? + Vec3::new(0.0, 0.6, 0.0);
                    let instance = Instance::new(place, -turn, 1.0, slot.root, 4000 + index as u32);
                    self.play.sunder.drop_in(Instance { flags: instance.flags | slot.flags, ..instance })
                }
            };
            if !done {
                return Err(format!("There is no room for {} here now.", an(name)));
            }
        }
        Ok(vec![if count == 1 { format!("There is {} in front of you.", an(name)) } else { format!("There are {count} of them in front of you.") }])
    }
}

/// The ground some way ahead, in plain sight. Above a sea it must be dry and
/// about as high as here; if it is not, places to the sides and nearer are tried as well.
fn footing(terrain: &Terrain, colliders: &Colliders, from: Vec3, yaw: f32, distance: f32, sea: Option<f32>, taken: &[Vec3]) -> Option<Vec3> {
    let here = terrain.surface(from.x, from.z).0;
    [1.0, 0.9, 0.8].into_iter().flat_map(|nearer| [0.0, 0.15, -0.15, 0.3, -0.3, 0.45, -0.45, 0.6, -0.6].map(|aside| (nearer, aside))).find_map(|(nearer, aside)| {
        let turn = yaw + aside;
        let p = from + Vec3::new(turn.sin(), 0.0, -turn.cos()) * distance * nearer;
        let ground = terrain.surface(p.x, p.z).0;
        let good = sea.is_none_or(|sea| ground > sea + 0.1 && (ground - here).abs() < 0.5 * distance.clamp(4.0, 10.0));
        let spot = Vec3::new(p.x, ground, p.z);
        let (eye, up) = (from + Vec3::new(0.0, 1.5, 0.0), Vec3::new(0.0, 1.0, 0.0));
        let to = spot + up - eye;
        let clear = || colliders.sweep(terrain, eye, to.normalized_or(up), 0.1, to.length()) > to.length() - 0.3;
        let apart = taken.iter().all(|other| (*other - spot).length() > 0.13 * distance);
        (good && apart && clear()).then_some(spot)
    })
}

/// What can be brought here: some animals, and solid things of handy size.
pub fn spawnable(world: &World) -> Vec<String> {
    let mut kinds: Vec<String> = Vec::new();
    if world.assets.iter().any(|asset| asset.name == "gull") {
        kinds.extend(["crab", "gull", "deer", "butterfly"].map(str::to_owned));
    }
    for asset in &world.assets {
        let growing = asset.name == "crag" || asset.name.starts_with("pool ") || asset.name.starts_with("boat ") || Species::ALL.iter().any(|species| species.name() == asset.name);
        let handy = world.colliders.solid(asset.root).is_some_and(|shape| shape.bounds().0 < 3.6);
        if handy && !growing && !kinds.contains(&asset.name) {
            kinds.push(asset.name.clone());
        }
    }
    kinds
}

/// The table in WORLD.md.
pub fn markdown() -> String {
    let mut out = "| Command | |\n|---|---|\n".to_owned();
    for spec in COMMANDS {
        out += &format!("| `{}` | {} |\n", spec.example, spec.about);
    }
    out
}

const COLUMNS: usize = ((OVERLAY_SIZE[0] - 16) / ADVANCE) as usize;
const ROWS: usize = ((OVERLAY_SIZE[1] - 40) / LINE) as usize;
const REMEMBERED: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    Asked,
    Answer,
    Trouble,
    Aside,
}

/// The line being typed, and everything said so far.
#[derive(Clone, Debug)]
pub struct Console {
    line: String,
    /// How many letters are before the cursor.
    cursor: usize,
    said: Vec<(String, Tone)>,
    history: Vec<String>,
    /// Which line of the history is shown, counted from the latest.
    recalled: Option<usize>,
    /// What was being typed before looking back.
    draft: String,
}

impl Default for Console {
    fn default() -> Self {
        let welcome = "Type help for the commands. Tab completes, Up brings back, Esc closes.";
        Self {
            line: String::new(), cursor: 0, said: vec![(welcome.to_owned(), Tone::Aside)],
            history: Vec::new(), recalled: None, draft: String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    Erase,
    Delete,
    Left,
    Right,
    Home,
    End,
    Older,
    Newer,
}

impl Console {
    fn byte(&self, letter: usize) -> usize {
        self.line.char_indices().nth(letter).map_or(self.line.len(), |(at, _)| at)
    }

    fn replace(&mut self, line: String) {
        self.cursor = line.chars().count();
        self.line = line;
    }

    /// Text typed. The ` that opened the console is not part of it.
    pub fn write(&mut self, text: &str) {
        for character in text.chars().filter(|c| (' '..='~').contains(c) && *c != '`') {
            if self.line.len() < COLUMNS - 4 {
                self.line.insert(self.byte(self.cursor), character);
                self.cursor += 1;
            }
        }
        self.recalled = None;
    }

    pub fn edit(&mut self, edit: Edit) {
        let length = self.line.chars().count();
        match edit {
            Edit::Erase if self.cursor > 0 => {
                self.line.remove(self.byte(self.cursor - 1));
                self.cursor -= 1;
            }
            Edit::Delete if self.cursor < length => {
                self.line.remove(self.byte(self.cursor));
            }
            Edit::Left => self.cursor = self.cursor.saturating_sub(1),
            Edit::Right => self.cursor = (self.cursor + 1).min(length),
            Edit::Home => self.cursor = 0,
            Edit::End => self.cursor = length,
            Edit::Older => {
                let next = self.recalled.map_or(0, |index| index + 1);
                if next < self.history.len() {
                    if self.recalled.is_none() {
                        self.draft = self.line.clone();
                    }
                    self.recalled = Some(next);
                    self.replace(self.history[self.history.len() - 1 - next].clone());
                }
            }
            Edit::Newer => match self.recalled {
                Some(0) => {
                    self.recalled = None;
                    let draft = std::mem::take(&mut self.draft);
                    self.replace(draft);
                }
                Some(index) => {
                    self.recalled = Some(index - 1);
                    self.replace(self.history[self.history.len() - index].clone());
                }
                None => {}
            },
            _ => {}
        }
    }

    /// Finishes the word before the cursor as far as only one way is open,
    /// and otherwise shows the ways there are.
    pub fn complete(&mut self, places: &[Place], kinds: &[String]) {
        let end = self.byte(self.cursor);
        // Only the last of several commands is being typed.
        let start = self.line[..end].rfind(';').map_or(0, |at| at + 1);
        let typed = self.line[start..end].trim_start().to_lowercase();
        let (options, word): (Vec<String>, String) = match typed.split_once(' ') {
            None => (COMMANDS.iter().map(|spec| spec.name.to_owned()).collect(), typed.clone()),
            Some((name, rest)) => (values(name, places, kinds), rest.trim_start().to_owned()),
        };
        let fitting: Vec<&String> = options.iter().filter(|option| option.starts_with(&word)).collect();
        let Some(first) = fitting.first() else { return };
        let shared = fitting.iter().fold(first.len(), |shared, other| {
            shared.min(first.bytes().zip(other.bytes()).take_while(|(a, b)| a == b).count())
        });
        let mut added = first[word.len()..shared.max(word.len())].to_owned();
        if let [only] = fitting[..] {
            if !typed.contains(' ') && !values(only, places, kinds).is_empty() {
                added.push(' ');
            }
        } else if added.is_empty() {
            let choices = fitting.iter().map(|option| option.as_str()).collect::<Vec<_>>().join(", ");
            self.say(&choices, Tone::Aside);
        }
        self.write(&added);
    }

    /// Takes the finished line.
    pub fn take(&mut self) -> String {
        let line = std::mem::take(&mut self.line).trim().to_owned();
        (self.cursor, self.recalled) = (0, None);
        if !line.is_empty() {
            self.said.push((format!("> {line}"), Tone::Asked));
            if self.history.last() != Some(&line) {
                self.history.push(line.clone());
            }
        }
        line
    }

    pub fn answer(&mut self, lines: &[(String, bool)]) {
        for (line, fine) in lines {
            self.say(line, if *fine { Tone::Answer } else { Tone::Trouble });
        }
    }

    fn say(&mut self, text: &str, tone: Tone) {
        // Broken between words, as wide as the sheet.
        let mut row = String::new();
        for word in text.split(' ') {
            if !row.is_empty() && row.len() + 1 + word.len() > COLUMNS {
                self.said.push((std::mem::take(&mut row).trim_end().to_owned(), tone));
            } else if !row.is_empty() {
                row.push(' ');
            }
            // Runs of spaces keep columns apart.
            row.push_str(word);
            if word.is_empty() && row.is_empty() {
                row.push(' ');
            }
        }
        self.said.push((row, tone));
        let excess = self.said.len().saturating_sub(REMEMBERED);
        self.said.drain(..excess);
    }

    pub fn draw(&self, sheet: &mut Sheet) {
        sheet.clear();
        sheet.fill(0, 0, OVERLAY_SIZE[0], OVERLAY_SIZE[1], PAPER);
        let shown = &self.said[self.said.len().saturating_sub(ROWS)..];
        for (row, (line, tone)) in shown.iter().enumerate() {
            let ink = match tone {
                Tone::Asked => KEY,
                Tone::Answer => PLAIN,
                Tone::Trouble => ALERT,
                Tone::Aside => QUIET,
            };
            sheet.text(8, 8 + row as u32 * LINE, line, ink);
        }
        let y = OVERLAY_SIZE[1] - 18;
        sheet.fill(0, y - 5, OVERLAY_SIZE[0], 23, BAR);
        let x = sheet.text(8, y, "> ", KEY);
        sheet.text(x, y, &self.line, TITLE);
        sheet.fill(x + self.cursor as u32 * ADVANCE, y + 8, 5, 2, KEY);
    }
}

/// Words a command accepts.
fn values(command: &str, places: &[Place], kinds: &[String]) -> Vec<String> {
    let owned = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
    match ALIASES.iter().find(|(alias, _)| *alias == command).map_or(command, |(_, name)| name) {
        "time" => owned(&HOURS.map(|hour| hour.0)),
        "season" => owned(&SEASONS),
        "weather" => owned(&Weather::ALL.map(|weather| weather.0)),
        "tide" => owned(&TIDES.map(|tide| tide.0)),
        "detail" => owned(&PRESETS),
        "slowmo" => owned(&["off"]),
        "help" => COMMANDS.iter().map(|spec| spec.name.to_owned()).collect(),
        "go" => places.iter().map(|place| place.name.clone()).collect(),
        "spawn" => kinds.to_vec(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::places::tests::island;

    fn one(text: &str) -> Result<Command, String> {
        parse(text).map(|mut commands| commands.remove(0))
    }

    #[test]
    fn times_of_day_are_understood_in_several_ways() {
        for (text, hour) in [("time 18:30", 18.5), ("TIME 7", 7.0), ("time 6.25", 6.25), ("time 24:00", 0.0), ("hour noon", 12.0), ("time golden", 17.2)] {
            assert_eq!(one(text), Ok(Command::Time(hour)), "{text}");
        }
        for text in ["time 25", "time 12:75", "time -3", "time 1e99", "time nan", "time 5 6"] {
            assert!(one(text).is_err(), "{text}");
        }
        assert_eq!((clock(18.5), clock(23.9999), clock(0.0)), ("18:30".to_owned(), "00:00".to_owned(), "00:00".to_owned()));
    }

    #[test]
    fn every_command_reads_its_own_example_and_has_help() {
        for spec in COMMANDS {
            assert!(one(spec.example).is_ok(), "{}", spec.example);
            assert_eq!(one(&format!("help {}", spec.name)), Ok(Command::Help(Some(spec.name))));
            assert!(spec.example.len() < 16 && spec.about.len() < COLUMNS - 16, "{}", spec.name);
        }
        for (alias, name) in ALIASES {
            assert!(COMMANDS.iter().any(|spec| spec.name == name), "{alias}");
        }
    }

    #[test]
    fn the_guide_lists_these_very_commands() {
        let guide = include_str!("../../WORLD.md");
        assert!(guide.contains(markdown().trim_end()), "Replace the table of commands in WORLD.md with:\n\n{}", markdown());
    }

    #[test]
    fn values_are_read_and_checked() {
        for (text, command) in [
            ("season fall", Command::Season(1.0)),
            ("weather storm", Command::Weather(Weather::Storm)),
            ("wind 1.2", Command::Wind(1.2)),
            ("tide auto", Command::Tide(None)),
            ("tide -0.5", Command::Tide(Some(-0.5))),
            ("go 10 -20", Command::Go(Goal::Point(10.0, None, -20.0))),
            ("go 10,5,-20", Command::Go(Goal::Point(10.0, Some(5.0), -20.0))),
            ("go round bed", Command::Go(Goal::Named("round bed".to_owned()))),
            ("spawn crab 3", Command::Spawn("crab".to_owned(), 3)),
            ("spawn log", Command::Spawn("log".to_owned(), 1)),
            ("detail medium", Command::Detail(Fineness::Level("medium"))),
            ("detail 1.5", Command::Detail(Fineness::Surfels(1.5))),
            ("slowmo off", Command::Slowmo(1.0)),
            ("heal", Command::Mend),
            ("shot Sunset-1.png", Command::Shot(Some("Sunset-1".to_owned()))),
            ("wind", Command::Show("wind")),
        ] {
            assert_eq!(one(text), Ok(command), "{text}");
        }
        for text in ["wind 9", "tide 3", "spawn crab 99", "detail 0", "slowmo 0", "shot ../up", "fly high", "go 1 2 3 4"] {
            assert!(one(text).is_err(), "{text}");
        }
    }

    #[test]
    fn mistakes_get_the_closest_suggestion() {
        for (text, near) in [
            ("tiem 5", "'time'"), ("wether storm", "'weather'"), ("weather strom", "'storm'"), ("time gold", "'golden'"),
            ("sea", "'season'"), ("detail hgih", "'high'"), ("help spwn", "'spawn'"), ("season wintr", "'winter'"),
        ] {
            let error = one(text).unwrap_err();
            assert!(error.contains(near), "{text}: {error}");
        }
        assert!(one("xyzzyplugh").unwrap_err().contains("Type help"));
        assert_eq!((edits("storm", "strom"), edits("", "abc"), edits("same", "same")), (1, 3, 0));
    }

    #[test]
    fn several_commands_share_a_line() {
        assert_eq!(parse("time 18:30; weather storm;"), Ok(vec![Command::Time(18.5), Command::Weather(Weather::Storm)]));
        assert_eq!(parse(" ; "), Ok(vec![]));
    }

    fn on_stage(test: impl FnOnce(&mut Stage)) {
        let world = island();
        let places = places::all(world);
        let original = Environment::default();
        let (mut play, mut environment, mut choice, mut pace) = (Play::new(world), original, Choice::default(), 1.0);
        test(&mut Stage {
            world, play: &mut play, places: &places, environment: &mut environment, original: &original,
            choice: &mut choice, pace: &mut pace, errands: Vec::new(),
        });
    }

    #[test]
    fn commands_change_the_world_and_reset_undoes_them() {
        on_stage(|stage| {
            let answers = stage.enter("time 18:30; weather storm; season winter; tide low; slowmo 0.5; detail low; go beach; nonsense; wind 2");
            assert_eq!(answers.iter().filter(|(_, fine)| !fine).count(), 1, "{answers:?}");
            assert_eq!((stage.environment.hour, stage.environment.season, stage.environment.wind), (18.5, 2.0, 2.0));
            assert!(stage.environment.cloudiness > 0.9 && stage.environment.sea_level() < 0.0);
            assert_eq!((*stage.pace, stage.choice.quality.lod_pixels), (0.5, 1.7));
            assert!((stage.play.player.position - stage.world.start.0).length() > 20.0);
            assert_eq!(stage.errands, vec![Errand::Moved]);
            stage.enter("reset");
            assert_eq!((*stage.environment, *stage.pace), (*stage.original, 1.0));
            assert_eq!(stage.play.player.position, stage.world.start.0);
        });
    }

    #[test]
    fn spawned_things_arrive_and_stay_solid() {
        on_stage(|stage| {
            let kinds = spawnable(stage.world);
            println!("{kinds:?}");
            for kind in ["log", "rock", "lantern", "crab"] {
                assert!(kinds.iter().any(|other| other == kind), "{kind}: {kinds:?}");
            }
            stage.play.wildlife.sense(stage.environment, &stage.world.camera);
            for _ in 0..10 {
                stage.play.update(1.0 / 60.0, &Default::default(), stage.world);
            }
            for kind in ["crab", "gull", "deer", "butterfly"] {
                assert!(stage.enter(&format!("spawn {kind}"))[0].1, "{kind}");
                stage.play.update(1.0 / 60.0, &Default::default(), stage.world);
                let shown = if kind == "butterfly" { "butterfly" } else { kind };
                let near = places::nearest(stage.world, stage.play, stage.play.player.position, 40);
                assert!(near.iter().any(|(name, _, distance)| name == shown && *distance < 18.0), "{kind}: {near:?}");
                // Still there after three seconds, except for the gull, which flies on.
                for _ in 0..180 {
                    stage.play.update(1.0 / 60.0, &Default::default(), stage.world);
                }
                let near = places::nearest(stage.world, stage.play, stage.play.player.position, 40);
                let left = near.iter().find(|(name, ..)| name == shown).map(|(.., distance)| *distance);
                println!("{kind}: {left:?}");
                assert!(kind == "gull" || left.is_some_and(|distance| distance < 19.0), "{kind}: {near:?}");
            }
            // At the edge of the sea, land animals come to dry land or not at all.
            stage.enter("go torii");
            let sea = stage.environment.sea_level();
            for turn in 0..8 {
                stage.play.follow.yaw = turn as f32 * std::f32::consts::FRAC_PI_4;
                if stage.enter("spawn deer")[0].1 {
                    stage.play.update(1.0 / 60.0, &Default::default(), stage.world);
                    let here = stage.play.player.position;
                    let deer = places::nearest(stage.world, stage.play, here, 40);
                    let deer = deer.iter().find(|(name, ..)| name == "deer").map(|(_, at, _)| *at).unwrap();
                    assert!(deer.y > sea && (deer - here).length() < 20.0, "{turn}: {deer:?} from {here:?}, sea {sea}");
                }
            }
            // Several do not stand inside each other.
            stage.enter("go glade");
            assert!(stage.enter("spawn deer 3")[0].1);
            stage.play.update(1.0 / 60.0, &Default::default(), stage.world);
            let deer = stage.world.assets.iter().find(|asset| asset.name == "deer").unwrap().root;
            let here = stage.play.player.position;
            let stand: Vec<Vec3> = stage.play.wildlife.instances().filter(|part| part.root == deer)
                .map(|part| Vec3::new(part.position[0], part.position[1], part.position[2])).filter(|at| (*at - here).length() < 20.0).collect();
            println!("{:?}", stand.iter().map(|at| *at - here).collect::<Vec<_>>());
            assert!(stand.len() >= 3, "{stand:?}");
            assert!((1..stand.len()).all(|index| stand[..index].iter().all(|other| (*other - stand[index]).length() > 1.4)), "{stand:?}");
            stage.enter("reset");
            let answers = stage.enter("spawn log");
            assert!(answers[0].1, "{answers:?}");
            assert_eq!(stage.play.sunder.pieces(), 1);
            for _ in 0..300 {
                stage.play.update(1.0 / 60.0, &Default::default(), stage.world);
            }
            let log = stage.play.sunder.instances().next().unwrap();
            let ground = stage.world.terrain.height(log.position[0], log.position[2]);
            assert!((log.position[1] - ground).abs() < 0.6, "{} on {ground}", log.position[1]);
            let near = places::nearest(stage.world, stage.play, stage.play.player.position, 40);
            assert!(!near.is_empty());
            assert!(!stage.enter("spawn unicorn")[0].1);
            stage.enter("mend");
            assert_eq!(stage.play.sunder.pieces(), 0);
        });
    }

    #[test]
    fn every_place_can_be_reached_by_name() {
        on_stage(|stage| {
            for place in stage.places {
                let answers = stage.enter(&format!("go {}", place.name));
                assert!(answers[0].1, "{answers:?}");
            }
            assert!(stage.enter("go tori")[0].0.contains("'torii'"));
            assert!(!stage.enter("go 3000 3000")[0].1);
        });
    }

    #[test]
    fn the_line_can_be_edited_and_brought_back() {
        let mut console = Console::default();
        console.write("tim`e 5");
        for _ in 0..2 {
            console.edit(Edit::Left);
        }
        console.edit(Edit::Erase);
        console.write("e");
        console.edit(Edit::End);
        console.edit(Edit::Erase);
        console.write("7");
        assert_eq!(console.take(), "time 7");
        console.write("fly");
        assert_eq!(console.take(), "fly");
        console.write("dra");
        console.edit(Edit::Older);
        assert_eq!(console.line, "fly");
        console.edit(Edit::Older);
        console.edit(Edit::Older);
        assert_eq!(console.line, "time 7");
        console.edit(Edit::Newer);
        console.edit(Edit::Newer);
        assert_eq!(console.line, "dra", "what was being typed comes back");
        console.edit(Edit::Erase);
        assert_eq!((console.line.as_str(), console.cursor), ("dr", 2));
    }

    #[test]
    fn tab_completes_commands_and_values() {
        let kinds = ["crab".to_owned(), "crate".to_owned()];
        let complete = |text: &str| {
            let mut console = Console::default();
            console.write(text);
            console.complete(&[], &kinds);
            console.line
        };
        for (text, expected) in [
            ("we", "weather "), ("weather st", "weather storm"), ("fl", "fly"), ("s", "s"), ("sp", "spawn "), ("spawn c", "spawn cra"),
            ("time dusk; wea", "time dusk; weather "), ("heal x", "heal x"), ("qqq", "qqq"), ("sl", "slowmo "),
        ] {
            assert_eq!(complete(text), expected, "{text}");
        }
    }

    #[test]
    fn long_answers_are_broken_between_words() {
        let mut console = Console::default();
        console.answer(&[("word ".repeat(60), true)]);
        assert!(console.said.iter().all(|(line, _)| line.len() <= COLUMNS), "{:?}", console.said);
        console.answer(&[(format!("{:<16}about", "time"), true)]);
        assert_eq!(console.said.last().unwrap().0, format!("{:<16}about", "time"));
        for _ in 0..500 {
            console.answer(&[("x".to_owned(), true)]);
        }
        assert!(console.said.len() <= REMEMBERED);
        console.draw(&mut Sheet::default());
    }
}
