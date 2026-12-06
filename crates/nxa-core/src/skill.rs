//! Validated Skill identifiers shared by frontends and tool adapters.
//!
//! An identifier is source-qualified (`user:name` or `project:name`). Paths
//! are never accepted, and names follow the same lower-case slug rules as the
//! Skill catalog.

use std::io;

/// Source-qualified Skill identifier. Identical names in different sources
/// never replace each other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillId {
    project: bool,
    name: String,
}

impl SkillId {
    /// Whether the ID belongs to the local user catalog.
    #[must_use]
    pub fn is_user(&self) -> bool {
        !self.project
    }

    /// Whether the ID belongs to the project catalog.
    #[must_use]
    pub fn is_project(&self) -> bool {
        self.project
    }

    /// The validated source-local name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Builds an identifier from an already validated source and name.
    #[must_use]
    pub fn from_parts(project: bool, name: String) -> Self {
        Self { project, name }
    }

    /// Parse `user:name` or `project:name`; paths are never accepted.
    pub fn parse(id: &str) -> io::Result<Self> {
        let (source, name) = id
            .split_once(':')
            .ok_or_else(|| invalid("invalid Skill ID"))?;
        if !valid_name(name) {
            return Err(invalid("invalid Skill ID"));
        }
        let project = match source {
            "user" => false,
            "project" => true,
            _ => return Err(invalid("unknown Skill source")),
        };
        Ok(Self {
            project,
            name: name.to_owned(),
        })
    }
}

impl std::fmt::Display for SkillId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}:{}",
            if self.project { "project" } else { "user" },
            self.name
        )
    }
}

/// A Skill name is a lower-case ASCII slug with single interior hyphens.
#[must_use]
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
