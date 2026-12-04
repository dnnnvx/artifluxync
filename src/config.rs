//! The config file (TOML). Per-value rules live in the newtypes, so a value that
//! parsed is valid; rules across fields are checked once in `parse`.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::unpack;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub root: PathBuf,
    pub interval_secs: u64,
    #[serde(default)]
    pub limits: Limits,
    #[serde(rename = "source")]
    pub sources: Vec<Source>,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub max_download_bytes: u64,
    pub max_archive_bytes: u64,
    pub max_files: usize,
    pub max_file_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_download_bytes: 64 << 20,
            max_archive_bytes: 256 << 20,
            max_files: 10_000,
            max_file_bytes: 10 << 20,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub namespace: String,
    pub gitrepository: String,
    pub include: Vec<Include>,
    pub dest: Dest,
}

/// A folder name directly under `root`.
///
/// Parse, don't validate: the field is private, so a `Dest` only exists through
/// `try_from`, and `publish` taking `&Dest` means every dest it sees passed the check.
/// A dest like "../space/notes" would make `cleanup` empty /space/notes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct Dest(String);

impl TryFrom<String> for Dest {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        // A leading dot also rules out "." and "..", and keeps dest apart from the
        // dot-prefixed names publish uses (.artifluxync, .<dest>.link).
        if s.is_empty() || s.starts_with('.') || s.contains(['/', '\0']) {
            return Err(format!(
                "dest {s:?} must be a plain folder name, not starting with a dot"
            ));
        }
        Ok(Self(s))
    }
}

impl Dest {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A path inside the repository: relative, plain components only.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Include(PathBuf);

impl TryFrom<String> for Include {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        let path = Path::new(&s);
        let plain = path.components().all(|c| matches!(c, Component::Normal(_)));
        if !plain || path.components().next().is_none() {
            return Err(format!(
                "include {s:?} must be a relative path without . or .."
            ));
        }
        // Normalized, so "docs/" and "docs" match the same entries.
        Ok(Self(path.components().collect()))
    }
}

impl AsRef<Path> for Include {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error(transparent)]
    Toml(#[from] toml::de::Error),
    #[error("{0}")]
    Invalid(String),
}

pub fn parse(text: &str) -> Result<Config, ConfigError> {
    let config: Config = toml::from_str(text)?;
    let invalid = |msg: String| Err(ConfigError::Invalid(msg));
    if !config.root.is_absolute() {
        return invalid(format!("root {:?} must be absolute", config.root));
    }
    if !(10..=86_400).contains(&config.interval_secs) {
        return invalid("interval_secs must be between 10 and 86400".into());
    }
    if config.sources.is_empty() {
        return invalid("no [[source]]".into());
    }
    let mut dests = HashSet::new();
    for source in &config.sources {
        let name = format!("{}/{}", source.namespace, source.gitrepository);
        if source.namespace.is_empty() || source.gitrepository.is_empty() {
            return invalid(format!(
                "source {name:?} needs a namespace and a gitrepository"
            ));
        }
        if source.include.is_empty() {
            return invalid(format!("source {name:?} includes nothing"));
        }
        if !dests.insert(&source.dest) {
            return invalid(format!("dest {:?} is used twice", source.dest.as_str()));
        }
    }
    Ok(config)
}

impl Config {
    pub fn interval(&self) -> Duration {
        Duration::from_secs(self.interval_secs)
    }
}

impl Limits {
    pub fn unpack(&self) -> unpack::Limits {
        unpack::Limits {
            max_files: self.max_files,
            max_file_bytes: self.max_file_bytes,
            max_archive_bytes: self.max_archive_bytes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(root: &str, interval: u64, sources: &str) -> String {
        format!("root = {root:?}\ninterval_secs = {interval}\n{sources}")
    }

    fn source(include: &str, dest: &str) -> String {
        format!(
            "[[source]]\nnamespace = \"silverbullet\"\ngitrepository = \"infra\"\n\
             include = {include}\ndest = {dest:?}\n"
        )
    }

    fn invalid(text: &str) -> bool {
        parse(text).is_err()
    }

    #[test]
    fn parses_and_fills_default_limits() {
        let text = config("/space", 60, &source(r#"["docs", "Library/x"]"#, "infra"))
            + "[limits]\nmax_files = 5\n";
        let config = parse(&text).unwrap();
        assert_eq!(config.interval(), Duration::from_secs(60));
        assert_eq!(config.limits.max_files, 5);
        assert_eq!(
            config.limits.max_file_bytes,
            Limits::default().max_file_bytes
        );
        let source = &config.sources[0];
        assert_eq!(source.dest, Dest("infra".into()));
        assert_eq!(source.include[1], Include("Library/x".into()));
    }

    #[test]
    fn rejects_bad_dest() {
        for dest in ["", ".", "..", ".hidden", "a/b", "infra/", "a\0b"] {
            let text = config("/space", 60, &source(r#"["docs"]"#, dest));
            assert!(invalid(&text), "{dest:?}");
        }
    }

    #[test]
    fn rejects_bad_include() {
        for include in ["/etc", "../x", "docs/../x", "", "./docs", "."] {
            let text = config("/space", 60, &source(&format!("[{include:?}]"), "infra"));
            assert!(invalid(&text), "{include:?}");
        }
    }

    #[test]
    fn rejects_empty_include_list() {
        assert!(invalid(&config("/space", 60, &source("[]", "infra"))));
    }

    #[test]
    fn rejects_duplicate_dest() {
        let sources = source(r#"["docs"]"#, "infra") + &source(r#"["other"]"#, "infra");
        assert!(invalid(&config("/space", 60, &sources)));
    }

    #[test]
    fn rejects_relative_root() {
        assert!(invalid(&config(
            "space",
            60,
            &source(r#"["docs"]"#, "infra")
        )));
    }

    #[test]
    fn rejects_interval_out_of_bounds() {
        for interval in [0, 9, 86_401] {
            let text = config("/space", interval, &source(r#"["docs"]"#, "infra"));
            assert!(invalid(&text), "{interval}");
        }
    }

    #[test]
    fn rejects_no_sources() {
        assert!(invalid(&config("/space", 60, "source = []\n")));
    }

    #[test]
    fn rejects_empty_names() {
        let text = config("/space", 60, &source(r#"["docs"]"#, "infra"))
            .replace("gitrepository = \"infra\"", "gitrepository = \"\"");
        assert!(invalid(&text));
    }

    #[test]
    fn rejects_unknown_fields() {
        let text = config("/space", 60, &source(r#"["docs"]"#, "infra"))
            .replace("include =", "includes =");
        assert!(invalid(&text));
    }
}
