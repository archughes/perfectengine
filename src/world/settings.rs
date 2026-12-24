//! Options kept in a `.env` file or in the environment.
//!
//! Every command-line option can be written there as WORLD_NAME, for instance
//! `WORLD_PRESET=low`. The environment beats the file, and the command line
//! beats both.
//!
//! [`KNOBS`] lists what a player can change while playing, and [`Pace`] keeps a
//! frame rate by lowering the quality a little at a time.

use std::path::Path;

use super::renderer::Quality;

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
    Knob { name: "preset", label: "DETAIL", values: &PRESETS },
    Knob { name: "target", label: "TARGET FRAME RATE", values: &["120", "60", "30", "0"] },
    Knob { name: "lod", label: "SURFEL SIZE", values: &["6", "4.5", "3.2", "2.4", "2", "1.7", "1.3", "1", "0.75", "0.5"] },
    Knob { name: "scale", label: "DRAWN SIZE", values: &["0.25", "0.3", "0.36", "0.4", "0.5", "0.6", "0.7", "0.85", "1"] },
    Knob { name: "shadows", label: "SHADOWS", values: SWITCH },
    Knob { name: "shadow", label: "SHADOW DETAIL", values: &["256", "384", "512", "768", "1024", "1280", "1536", "2048", "3072"] },
    Knob { name: "shadow_every", label: "FRAMES PER SHADOW", values: &["8", "6", "4", "3", "2", "1"] },
    Knob { name: "grass", label: "GRASS", values: SWITCH },
    Knob { name: "grass_distance", label: "GRASS DISTANCE", values: &["0.2", "0.4", "0.6", "0.8", "1"] },
    Knob { name: "lamps", label: "LAMPS", values: &["0", "4", "8", "16", "32", "48"] },
    Knob { name: "shafts", label: "SHAFTS OF LIGHT", values: SWITCH },
    Knob { name: "reflections", label: "REFLECTIONS", values: SWITCH },
    Knob { name: "flakes", label: "SNOW AND SPRAY", values: &["0", "0.25", "0.5", "1"] },
    Knob { name: "occlusion", label: "OCCLUSION", values: SWITCH },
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

impl Choice {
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
    fn lines(&self) -> Vec<(&'static str, Option<String>)> {
        let plain = Choice { quality: preset(self.preset).unwrap_or_default(), target: 0, ..*self };
        KNOBS
            .iter()
            .map(|knob| {
                let value = self.value(knob.name);
                (knob.name, (knob.name == "preset" || value != plain.value(knob.name)).then_some(value))
            })
            .collect()
    }

    /// The text of a `.env` file with this choice in it. All other lines stay.
    pub fn write(&self, text: &str) -> String {
        let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
        for (name, value) in self.lines() {
            let ours = |line: &String| {
                line.trim().split_once('=').and_then(|(key, _)| option(key, "1")).is_some_and(|found| found == format!("{name}=1"))
            };
            let at = lines.iter().position(ours);
            lines.retain(|line| !ours(line));
            if let Some(value) = value {
                let line = format!("{PREFIX}{}={value}", name.to_ascii_uppercase());
                lines.insert(at.unwrap_or(lines.len()).min(lines.len()), line);
            }
        }
        lines.join("\n") + "\n"
    }

    /// Keeps this choice in `.env` in the working directory.
    pub fn save(&self) -> Result<(), String> {
        let path = Path::new(".env");
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(format!(".env: {error}")),
        };
        std::fs::write(path, self.write(&text)).map_err(|error| format!(".env: {error}"))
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
    fn keeping_a_choice_leaves_other_lines_alone() {
        let quality = Quality { lod_pixels: 2.0, grass: false, ..Quality::low() };
        let choice = Choice { preset: "low", quality, target: 60 };
        let text = "# Mine\nWORLD_SCALE=0.5\nWORLD_SIZE=960x540\nOTHER=1\nWORLD_LOD=4 # big\n#WORLD_GRASS=on\n";
        let kept = choice.write(text);
        assert_eq!(kept, "# Mine\nWORLD_SIZE=960x540\nOTHER=1\nWORLD_LOD=2\n#WORLD_GRASS=on\nWORLD_PRESET=low\nWORLD_TARGET=60\nWORLD_GRASS=off\n");
        assert_eq!(parse(&kept)[0], "preset=low");
        assert_eq!(choice.write(&kept), kept);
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
