//! Result shapes for the `skills.*` and `project.complete` operations.
//!
//! These operations never start a run. They expose the same bounded local
//! catalogs the in-process TUI reads directly, computed against the child's
//! configuration and workspace root.

use serde_json::{Value, json};

use crate::envelope::{DecodeError, required_bool, required_str};

/// One discovered Skill entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillListEntry {
    /// Source-qualified `user:name` or `project:name` identity.
    pub id: String,
    /// Short, author-supplied description.
    pub description: String,
}

/// Result of `skills.list`, in discovery order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillList {
    /// Discovered entries.
    pub entries: Vec<SkillListEntry>,
}

/// Result of `skills.preview`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillPreview {
    /// Presentation title derived from the identity.
    pub title: String,
    /// Skill body without its frontmatter.
    pub text: String,
    /// Always false: an oversized body is rejected, never silently cut.
    pub truncated: bool,
}

/// Result of `project.complete`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectCompletion {
    /// Relative paths, directories with a trailing `/`.
    pub paths: Vec<String>,
    /// True when the scan or result limit stopped the traversal early.
    pub truncated: bool,
}

/// Encodes a `skills.list` result.
#[must_use]
pub fn encode_skill_list(list: &SkillList) -> Value {
    let entries = list
        .entries
        .iter()
        .map(|entry| {
            json!({
                "id": entry.id,
                "description": entry.description,
            })
        })
        .collect::<Vec<_>>();
    json!({ "entries": entries })
}

/// Decodes a `skills.list` result.
pub fn decode_skill_list(value: &Value) -> Result<SkillList, DecodeError> {
    let object = value
        .as_object()
        .ok_or(DecodeError::InvalidField("skills"))?;
    let entries = object
        .get("entries")
        .and_then(Value::as_array)
        .ok_or(DecodeError::MissingField("entries"))?
        .iter()
        .map(|entry| {
            let entry = entry
                .as_object()
                .ok_or(DecodeError::InvalidField("entries"))?;
            Ok(SkillListEntry {
                id: required_str(entry, "id")?.to_owned(),
                description: required_str(entry, "description")?.to_owned(),
            })
        })
        .collect::<Result<Vec<_>, DecodeError>>()?;
    Ok(SkillList { entries })
}

/// Encodes a `skills.preview` result.
#[must_use]
pub fn encode_skill_preview(preview: &SkillPreview) -> Value {
    json!({
        "title": preview.title,
        "text": preview.text,
        "truncated": preview.truncated,
    })
}

/// Decodes a `skills.preview` result.
pub fn decode_skill_preview(value: &Value) -> Result<SkillPreview, DecodeError> {
    let object = value
        .as_object()
        .ok_or(DecodeError::InvalidField("preview"))?;
    Ok(SkillPreview {
        title: required_str(object, "title")?.to_owned(),
        text: required_str(object, "text")?.to_owned(),
        truncated: required_bool(object, "truncated")?,
    })
}

/// Encodes a `project.complete` result.
#[must_use]
pub fn encode_project_completion(completion: &ProjectCompletion) -> Value {
    json!({
        "paths": completion.paths,
        "truncated": completion.truncated,
    })
}

/// Decodes a `project.complete` result.
pub fn decode_project_completion(value: &Value) -> Result<ProjectCompletion, DecodeError> {
    let object = value
        .as_object()
        .ok_or(DecodeError::InvalidField("completion"))?;
    let paths = object
        .get("paths")
        .and_then(Value::as_array)
        .ok_or(DecodeError::MissingField("paths"))?
        .iter()
        .map(|path| {
            path.as_str()
                .map(str::to_owned)
                .ok_or(DecodeError::InvalidField("paths"))
        })
        .collect::<Result<Vec<_>, DecodeError>>()?;
    Ok(ProjectCompletion {
        paths,
        truncated: required_bool(object, "truncated")?,
    })
}
