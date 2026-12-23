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
}
