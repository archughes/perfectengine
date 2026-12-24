//! Options kept in a `.env` file or in the environment.
//!
//! Every command-line option can be written there as WORLD_NAME, for instance
//! `WORLD_PRESET=low`. The environment beats the file, and the command line
//! beats both.

use std::path::Path;

const PREFIX: &str = "WORLD_";

/// The options in the text of a `.env` file, as `name=value`.
pub fn parse(text: &str) -> Vec<String> {
    text.lines().filter_map(|line| line.trim().split_once('=')).filter_map(|(key, value)| option(key, value)).collect()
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
}
