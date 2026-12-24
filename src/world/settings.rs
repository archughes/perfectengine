//! Options kept in a `.env` file or in the environment.
//!
//! Every command-line option can be written there as WORLD_NAME, for instance
//! `WORLD_PRESET=low`. The environment beats the file, and the command line
//! beats both.
//!
//! [`KNOBS`] lists what a player can change while playing, and [`Pace`] keeps a
//! frame rate by lowering the quality a little at a time.

use std::path::Path;

use super::renderer::{Quality, MAX_LIGHTS};

const PREFIX: &str = "WORLD_";

/// The options in the text of a `.env` file, as `name=value`. The preset comes
/// first, since it sets all others that have to do with quality.
pub fn parse(text: &str) -> Vec<String> {
    let mut found: Vec<String> =
        text.lines().filter_map(|line| line.trim().split_once('=')).filter_map(|(key, value)| option(key, value)).collect();
    found.sort_by_key(|option| !option.starts_with("preset="));
    found
}

/// The options from `.env` in the working directory, then those from the
/// environment.
pub fn load() -> Vec<String> {
    let mut found = std::fs::read_to_string(Path::new(".env")).map(|text| parse(&text)).unwrap_or_default();
    found.extend(std::env::vars_os().filter_map(|(key, value)| option(key.to_str()?, value.to_str()?)));
    found
}

/// Writes options to `.env` in the working directory, keeping everything else
/// in it. An option without a value is taken out.
pub fn save(options: &[(&str, Option<String>)]) -> Result<(), String> {
    let path = Path::new(".env");
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        // Whatever is in there, it must not be lost.
        Err(error) => return Err(format!(".env: {error}")),
    };
    std::fs::write(path, update(&text, options)).map_err(|error| format!(".env: {error}"))
}

/// The text of a `.env` file with some options changed. They end up together
/// and in the order given, because a preset undoes what stands before it.
pub fn update(text: &str, options: &[(&str, Option<String>)]) -> String {
    let own = |line: &str| {
        let key = line.split_once('=')?.0.trim().trim_start_matches("export ").trim().strip_prefix(PREFIX)?;
        options.iter().position(|(name, _)| name.eq_ignore_ascii_case(key))
    };
    let mut remarks = vec![""; options.len()];
    let mut lines: Vec<String> = Vec::new();
    let mut place = None;
    for line in text.lines() {
        match own(line) {
            Some(index) => {
                remarks[index] = line.find(" #").map_or("", |at| &line[line[..at].trim_end().len()..]);
                place = place.or(Some(lines.len()));
            }
            None => lines.push(line.to_owned()),
        }
    }
    let place = place.unwrap_or(lines.len());
    let made = options.iter().zip(remarks).filter_map(|((name, value), remark)| {
        Some(format!("{PREFIX}{}={}{remark}", name.to_ascii_uppercase(), value.as_ref()?))
    });
    lines.splice(place..place, made);
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    lines.into_iter().map(|line| line + end).collect()
}

fn option(key: &str, value: &str) -> Option<String> {
    let name = key.trim().trim_start_matches("export ").trim().strip_prefix(PREFIX)?;
    // A quoted value ends at its quote, others before a comment.
    let value = value.trim();
    let value = match value.chars().next() {
        Some(quote @ ('"' | '\'')) => value[1..].split(quote).next().unwrap_or(""),
        _ => value.split(" #").next().unwrap_or("").trim(),
    };
    (!name.is_empty() && !value.is_empty()).then(|| format!("{}={value}", name.to_ascii_lowercase()))
}

/// The presets from the fastest to the finest.
pub const PRESETS: [&str; 5] = ["minimum", "low", "medium", "high", "ultra"];

pub fn preset(name: &str) -> Option<Quality> {
    Some(match name {
        "minimum" => Quality::minimum(),
        "low" => Quality::low(),
        "medium" => Quality::medium(),
        "high" => Quality::default(),
        "ultra" => Quality { lod_pixels: 0.75, shadow_resolution: 3072, ..Quality::default() },
        _ => return None,
    })
}

/// A setting that can be changed while playing: the name of its option, what
/// to call it, and the values to step through, from the fastest to the finest.
pub struct Knob {
    pub name: &'static str,
    pub label: &'static str,
    values: &'static [&'static str],
}

const SWITCH: &[&str] = &["off", "on"];

pub const KNOBS: [Knob; 14] = [
    Knob { name: "preset", label: "Detail", values: &PRESETS },
    Knob { name: "target", label: "Target frame rate", values: &["120", "60", "30", "0"] },
    Knob { name: "lod", label: "Surfel size", values: &["6", "4.5", "3.2", "2.4", "2", "1.7", "1.3", "1", "0.75", "0.5"] },
    Knob { name: "scale", label: "Drawn size", values: &["0.25", "0.3", "0.36", "0.4", "0.5", "0.6", "0.7", "0.85", "1"] },
    Knob { name: "shadows", label: "Shadows", values: SWITCH },
    Knob { name: "shadow", label: "Shadow detail", values: &["256", "384", "512", "768", "1024", "1280", "1536", "2048", "3072"] },
    Knob { name: "shadow_every", label: "Frames per shadow", values: &["8", "6", "4", "3", "2", "1"] },
    Knob { name: "grass", label: "Grass", values: SWITCH },
    Knob { name: "grass_distance", label: "Grass distance", values: &["0.2", "0.4", "0.6", "0.8", "1"] },
    Knob { name: "lamps", label: "Lamps", values: &["0", "4", "8", "16", "32", "48"] },
    Knob { name: "shafts", label: "Shafts of light", values: SWITCH },
    Knob { name: "reflections", label: "Reflections", values: SWITCH },
    Knob { name: "flakes", label: "Snow and spray", values: &["0", "0.25", "0.5", "1"] },
    Knob { name: "occlusion", label: "Skip hidden surfels", values: SWITCH },
];

/// What a player has chosen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Choice {
    /// Where `quality` started from.
    pub preset: &'static str,
    pub quality: Quality,
    /// Frames per second to keep, 0 for no such wish.
    pub target: u32,
}

impl Default for Choice {
    fn default() -> Self {
        Self { preset: "high", quality: Quality::default(), target: 0 }
    }
}

impl Choice {
    /// Takes a value as its option is written. False if `name` is none of
    /// these settings.
    pub fn set(&mut self, name: &str, value: &str) -> Result<bool, String> {
        let number = |low: f32, high: f32| {
            let number = value.parse::<f32>().ok().filter(|number| (low..=high).contains(number));
            number.ok_or_else(|| format!("expected a number from {low} to {high}, got '{value}'"))
        };
        let whole = |low: u32, high: u32| {
            let number = value.parse::<u32>().ok().filter(|number| (low..=high).contains(number));
            number.ok_or_else(|| format!("expected a whole number from {low} to {high}, got '{value}'"))
        };
        let switch = || match value {
            "on" | "true" | "1" => Ok(true),
            "off" | "false" | "0" => Ok(false),
            _ => Err(format!("expected on or off, got '{value}'")),
        };
        let quality = &mut self.quality;
        match name {
            "preset" | "detail" => {
                let known = PRESETS.into_iter().find(|name| *name == value).and_then(|name| Some((name, preset(name)?)));
                (self.preset, self.quality) = known.ok_or_else(|| format!("expected {}, got '{value}'", PRESETS.join(", ")))?;
            }
            "target" => self.target = whole(0, 1000)?,
            "lod" => quality.lod_pixels = number(0.1, 64.0)?,
            "scale" => quality.scale = number(0.2, 1.0)?,
            "shadows" => quality.shadows = switch()?,
            "shadow" => quality.shadow_resolution = whole(64, 8192)?,
            "shadow_every" => quality.shadow_every = whole(1, 8)?,
            "grass" => quality.grass = switch()?,
            "grass_distance" => quality.grass_distance = number(0.1, 1.0)?,
            "lamps" => quality.lamps = whole(0, MAX_LIGHTS as u32)?,
            "shafts" => quality.shafts = switch()?,
            "reflections" => quality.reflections = switch()?,
            "flakes" => quality.flakes = number(0.0, 1.0)?,
            "occlusion" => quality.occlusion_culling = switch()?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Nothing was changed since the preset was chosen.
    pub fn exact(&self) -> bool {
        preset(self.preset) == Some(self.quality)
    }

    /// Turns a setting one step, unless it is at its end already.
    pub fn turn(&mut self, knob: &Knob, up: bool) {
        if let Some(value) = self.next(knob, up) {
            let turned = self.set(knob.name, value);
            debug_assert_eq!(turned, Ok(true));
        }
    }

    /// Turns a setting on, round and round.
    pub fn cycle(&mut self, knob: &Knob) {
        let value = self.next(knob, true).unwrap_or(knob.values[0]);
        let turned = self.set(knob.name, value);
        debug_assert_eq!(turned, Ok(true));
    }

    /// The value of a knob, as its option is written.
    pub fn value(&self, name: &str) -> String {
        let quality = &self.quality;
        let switch = |on: bool| if on { "on" } else { "off" }.to_owned();
        match name {
            "preset" => self.preset.to_owned(),
            "target" => self.target.to_string(),
            "lod" => quality.lod_pixels.to_string(),
            "scale" => quality.scale.to_string(),
            "shadows" => switch(quality.shadows),
            "shadow" => quality.shadow_resolution.to_string(),
            "shadow_every" => quality.shadow_every.to_string(),
            "grass" => switch(quality.grass),
            "grass_distance" => quality.grass_distance.to_string(),
            "lamps" => quality.lamps.to_string(),
            "shafts" => switch(quality.shafts),
            "reflections" => switch(quality.reflections),
            "flakes" => quality.flakes.to_string(),
            "occlusion" => switch(quality.occlusion_culling),
            _ => String::new(),
        }
    }

    /// The next finer (`up`) or faster value of a knob, if there is one.
    pub fn next(&self, knob: &Knob, up: bool) -> Option<&'static str> {
        let now = self.value(knob.name);
        let at = match (knob.values.iter().position(|value| *value == now), now.parse::<f32>()) {
            (Some(at), _) => at as i32,
            // Between two values: whichever is next on that side.
            (None, Ok(now)) => {
                let of = |value: &str| value.parse::<f32>().unwrap_or(0.0);
                let falling = of(knob.values[0]) > of(knob.values[knob.values.len() - 1]);
                let passed = knob.values.iter().filter(|value| if falling { of(value) > now } else { of(value) < now }).count() as i32;
                if up { passed - 1 } else { passed }
            }
            (None, Err(_)) => return None,
        };
        knob.values.get(usize::try_from(at + if up { 1 } else { -1 }).ok()?).copied()
    }

    /// The lines to keep in `.env`: the preset, and whatever differs from it.
    pub fn lines(&self) -> Vec<(&'static str, Option<String>)> {
        let plain = Choice { quality: preset(self.preset).unwrap_or_default(), target: 0, ..*self };
        // `detail` is another name for the preset; one of them is enough.
        let knobs = KNOBS.iter().map(|knob| {
            let value = self.value(knob.name);
            (knob.name, (knob.name == "preset" || value != plain.value(knob.name)).then_some(value))
        });
        std::iter::once(("detail", None)).chain(knobs).collect()
    }
}

/// Keeps a frame rate by drawing a smaller picture with larger surfels, one
/// step at a time, and takes the steps back when there is time to spare.
pub struct Pace {
    /// Seconds a frame may take; 0 leaves everything as it is.
    budget: f32,
    steps: u32,
    frames: Vec<f32>,
    /// Frames left to ignore after a change, which is slow in itself.
    settling: u32,
    /// Seconds on time so far, and how many it takes to try a step back up.
    on_time: f32,
    patience: f32,
    /// The last step was one up.
    risen: bool,
    pub struggling: bool,
}

impl Pace {
    pub const STEPS: u32 = 12;

    pub fn new(target: u32) -> Self {
        Self {
            budget: if target == 0 { 0.0 } else { 1.0 / target as f32 },
            steps: 0, frames: Vec::new(), settling: 10, on_time: 0.0, patience: 8.0, risen: false, struggling: false,
        }
    }

    pub fn steps(&self) -> u32 {
        self.steps
    }

    /// The quality to draw with. A step saves about a sixth of the pixels.
    pub fn apply(&self, quality: Quality) -> Quality {
        let steps = self.steps as i32;
        Quality {
            scale: (quality.scale * 0.92f32.powi(steps)).max(quality.scale.min(0.25)),
            lod_pixels: quality.lod_pixels * 1.03f32.powi(steps),
            ..quality
        }
    }

    /// Takes note of a frame. True if the quality has to change.
    pub fn note(&mut self, seconds: f32) -> bool {
        if self.budget == 0.0 {
            return false;
        }
        if self.settling > 0 {
            self.settling -= 1;
            return false;
        }
        self.frames.push(seconds);
        let total: f32 = self.frames.iter().sum();
        if total < 1.0 || self.frames.len() < 8 {
            return false;
        }
        let count = self.frames.len() as f32;
        // The clock is not exact, and a screen that is waited for even less so.
        let late = self.frames.iter().filter(|&&seconds| seconds > self.budget * 1.25).count() as f32 / count;
        let mean = total / count;
        self.frames.clear();
        let before = self.steps;
        if late > 0.1 || mean > self.budget * 1.1 {
            // Far off takes several steps at once, but a step up that failed is
            // only taken back: a screen that is waited for doubles the time.
            let most = if self.risen { 1.0 } else { 4.0 };
            let far = ((mean / self.budget).ln() / 0.17).round().clamp(1.0, most) as u32;
            self.steps = (self.steps + far).min(Self::STEPS);
            self.struggling = before == Self::STEPS;
            if self.risen {
                self.patience = (self.patience * 2.0).min(240.0);
            }
            (self.on_time, self.risen) = (0.0, false);
        } else {
            self.struggling = false;
            self.on_time += total;
            if self.on_time > self.patience && self.steps > 0 {
                self.steps -= 1;
                (self.on_time, self.risen) = (0.0, true);
            }
        }
        if self.steps != before {
            self.settling = 4;
        }
        self.steps != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_belongs_to_the_world_and_skips_the_rest() {
        let text = "# Quality\nWORLD_PRESET=low\n  WORLD_SIZE = 960x540  # small\nexport WORLD_WIND=\"0.4\"\n#WORLD_LOD=2\nPATH=x\nWORLD_LOD=\nWORLD_SHOT='a # b.png'\nnonsense";
        assert_eq!(parse(text), ["preset=low", "size=960x540", "wind=0.4", "shot=a # b.png"]);
    }

    #[test]
    fn saving_changes_its_own_lines_and_no_others() {
        let text = "# Mine\nSECRET=x y\nWORLD_LOD=9\n\n#WORLD_LOD=2.5\nexport WORLD_PRESET=low  # slow laptop\nWORLD_SIZE=960x540\nlast";
        let some = |text: &str| Some(text.to_owned());
        let saved = update(text, &[("preset", some("high")), ("lod", some("1.30"))]);
        assert_eq!(
            saved,
            "# Mine\nSECRET=x y\nWORLD_PRESET=high  # slow laptop\nWORLD_LOD=1.30\n\n#WORLD_LOD=2.5\nWORLD_SIZE=960x540\nlast\n"
        );
        assert_eq!(parse(&saved), ["preset=high", "lod=1.30", "size=960x540"]);
        // Again changes nothing, and an option can be taken out.
        assert_eq!(update(&saved, &[("preset", some("high")), ("lod", some("1.30"))]), saved);
        assert_eq!(update(&saved, &[("preset", some("low")), ("lod", None)]).matches("LOD").count(), 1);
        assert_eq!(update("", &[("preset", some("low")), ("lod", None)]), "WORLD_PRESET=low\n");
        assert_eq!(update("A=1\r\n", &[("preset", some("low"))]), "A=1\r\nWORLD_PRESET=low\r\n");
    }

    #[test]
    fn knobs_step_through_their_values_and_stop_at_the_ends() {
        let mut choice = Choice { preset: "low", quality: Quality::low(), target: 0 };
        for knob in &KNOBS {
            assert!(knob.values.iter().all(|value| !value.is_empty()));
            assert!(!choice.value(knob.name).is_empty(), "{} has no value", knob.name);
            assert!(choice.next(knob, true).is_some() || choice.next(knob, false).is_some(), "{} can't be changed", knob.name);
        }
        let lod = KNOBS.iter().find(|knob| knob.name == "lod").unwrap();
        assert_eq!((choice.next(lod, true), choice.next(lod, false)), (Some("1.3"), Some("2")));
        choice.quality.lod_pixels = 1.5;
        assert_eq!((choice.next(lod, true), choice.next(lod, false)), (Some("1.3"), Some("1.7")));
        choice.quality.lod_pixels = 0.5;
        assert_eq!(choice.next(lod, true), None);
    }

    #[test]
    fn what_differs_from_the_preset_is_worth_keeping() {
        let quality = Quality { lod_pixels: 2.0, grass: false, ..Quality::low() };
        let choice = Choice { preset: "low", quality, target: 60 };
        let kept = update("# Mine\nWORLD_SCALE=0.5\nWORLD_SIZE=960x540\nOTHER=1\n#WORLD_GRASS=on\n", &choice.lines());
        assert_eq!(kept, "# Mine\nWORLD_PRESET=low\nWORLD_TARGET=60\nWORLD_LOD=2\nWORLD_GRASS=off\nWORLD_SIZE=960x540\nOTHER=1\n#WORLD_GRASS=on\n");
        assert_eq!(update(&kept, &choice.lines()), kept);
        // Read again, it is the same choice.
        let mut again = Choice::default();
        for line in parse(&kept) {
            let (name, value) = line.split_once('=').unwrap();
            assert_eq!(again.set(name, value), Ok(!["size"].contains(&name)));
        }
        assert_eq!(again, choice);
        assert!(!again.exact() && again.set("detail", "medium") == Ok(true) && again.exact());
        assert!(again.set("lod", "0").is_err() && again.set("preset", "huge").is_err() && again.set("grass", "maybe").is_err());
    }

    /// Plays `seconds` on a card that needs `cost` seconds for a frame drawn in
    /// full, on a screen that shows a new picture 60 times a second.
    fn play(pace: &mut Pace, cost: f32, seconds: f32) -> u32 {
        let (mut time, mut changes) = (0.0, 0);
        while time < seconds {
            let share = pace.apply(Quality::default()).scale.powi(2);
            let frame = (cost * share * 60.0).ceil().max(1.0) / 60.0;
            time += frame;
            changes += u32::from(pace.note(frame));
        }
        changes
    }

    #[test]
    fn the_pace_is_found_and_then_kept() {
        let mut pace = Pace::new(60);
        assert_eq!(play(&mut pace, 0.012, 60.0), 0);
        play(&mut pace, 0.04, 30.0);
        assert!((5..=8).contains(&pace.steps()), "{} steps", pace.steps());
        // Every try to go back up is followed by a longer wait.
        assert!(play(&mut pace, 0.04, 600.0) < 16);
        play(&mut pace, 0.012, 1500.0);
        assert_eq!(pace.steps(), 0);
        play(&mut pace, 1.0, 60.0);
        assert!(pace.struggling && pace.steps() == Pace::STEPS);
        assert!(!Pace::new(0).note(1.0));
    }
}
