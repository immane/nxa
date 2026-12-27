//! Web project browsing and preview reads confined to the startup checkout.

use std::io::Read;
use std::time::{Duration, Instant};

use nxa_core::{ApprovedScope, CancellationToken};

use super::*;
use crate::contract::{
    BROWSE_RESULT_LIMIT, BROWSE_SCAN_LIMIT, IMAGE_MAX_BYTES, MAX_PATH_LEN, MAX_QUERY_LEN,
    image_extension, image_matches,
};

/// One bounded directory browse result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectBrowse {
    /// Relative names paired with whether each entry is a directory.
    pub entries: Vec<(String, bool)>,
    /// True when the scan or result limit hid additional entries.
    pub truncated: bool,
}

pub struct ProjectImageReader {
    roots: Roots,
}

impl ProjectImageReader {
    pub fn bind(root: &Path) -> Option<Self> {
        Some(Self {
            roots: bind_roots(root, &profile().ok()?, true).ok()?,
        })
    }

    pub fn browse(&self, directory: &str, query: &str) -> Option<ProjectBrowse> {
        if directory.len() > MAX_PATH_LEN
            || query.len() > MAX_QUERY_LEN
            || directory.contains('\\')
            || !safe(directory)
            || !safe(query)
        {
            return None;
        }
        if !directory.is_empty()
            && directory
                .split('/')
                .any(|name| name.is_empty() || hidden(name))
        {
            return None;
        }
        let path = Path::new(directory);
        let context = context();
        let project = self.roots.project.bind().ok()?;
        let home = self.roots.home.bind().ok()?;
        let initial = Protection::capture(&project, &home, &context).ok()?;
        if initial.blocks_path(path) {
            return None;
        }
        let mut directory = project.open_directory(path).ok()?;
        let actual = directory.actual_path().ok()?;
        if initial.blocks(&actual, directory.identity()) {
            return None;
        }
        let query = query.to_lowercase();
        let mut results = Vec::new();
        let mut truncated = false;
        if query.is_empty() {
            let listing = directory.list(BROWSE_SCAN_LIMIT).ok()?;
            truncated = listing.truncated;
            let entries = listing.entries;
            let protection = Protection::capture(&project, &home, &context).ok()?;
            if directory.actual_path().ok()? != actual
                || protection.blocks(&actual, directory.identity())
            {
                return None;
            }
            for entry in entries {
                context.check_active().ok()?;
                let Some(name) = entry
                    .name
                    .to_str()
                    .filter(|name| safe(name) && !hidden(name))
                else {
                    continue;
                };
                let Ok(Some((id, current))) = directory.inspect_entry(&entry.name) else {
                    continue;
                };
                if current.parent() == Some(actual.as_path())
                    && current.file_name() == Some(entry.name.as_os_str())
                    && !protection.blocks(&current, id)
                {
                    results.push((name.to_owned(), entry.is_dir));
                }
            }
        } else {
            let mut pending = vec![(Path::new(directory).to_path_buf(), String::new())];
            let mut visited = 0usize;
            while let Some((relative, prefix)) = pending.pop() {
                if visited >= BROWSE_SCAN_LIMIT {
                    truncated = true;
                    break;
                }
                let Ok(mut opened) = project.open_directory(&relative) else {
                    continue;
                };
                let Ok(opened_actual) = opened.actual_path() else {
                    continue;
                };
                if initial.blocks(&opened_actual, opened.identity()) {
                    continue;
                }
                let remaining = BROWSE_SCAN_LIMIT - visited;
                let Ok(listing) = opened.list(remaining) else {
                    continue;
                };
                let Ok(protection) = Protection::capture(&project, &home, &context) else {
                    continue;
                };
                if opened.actual_path().ok().as_ref() != Some(&opened_actual)
                    || protection.blocks(&opened_actual, opened.identity())
                {
                    continue;
                }
                visited += listing.scanned;
                truncated |= listing.truncated;
                for entry in listing.entries {
                    context.check_active().ok()?;
                    let Some(name) = entry
                        .name
                        .to_str()
                        .filter(|name| safe(name) && !hidden(name))
                    else {
                        continue;
                    };
                    let display = if prefix.is_empty() {
                        name.to_owned()
                    } else {
                        format!("{prefix}/{name}")
                    };
                    if display.len() > MAX_PATH_LEN {
                        continue;
                    }
                    let Ok(Some((id, current))) = opened.inspect_entry(&entry.name) else {
                        continue;
                    };
                    if current.parent() != Some(opened_actual.as_path())
                        || current.file_name() != Some(entry.name.as_os_str())
                        || protection.blocks(&current, id)
                    {
                        continue;
                    }
                    if name.to_lowercase().contains(&query) {
                        results.push((display.clone(), entry.is_dir));
                    }
                    if entry.is_dir {
                        pending.push((current, display));
                    }
                }
                if truncated {
                    break;
                }
            }
        }
        results.sort_unstable_by(|(a, ad), (b, bd)| bd.cmp(ad).then_with(|| a.cmp(b)));
        if results.len() > BROWSE_RESULT_LIMIT {
            results.truncate(BROWSE_RESULT_LIMIT);
            truncated = true;
        }
        Some(ProjectBrowse {
            entries: results,
            truncated,
        })
    }

    /// The Server returns these bytes with an opaque content type; the Web
    /// client decodes them as an image, never as a document.
    pub fn read(&self, raw: &str) -> Result<Vec<u8>, &'static str> {
        let invalid = "image path is invalid";
        if raw.is_empty() || raw.len() > MAX_PATH_LEN || !safe(raw) {
            return Err(invalid);
        }
        let path = Path::new(raw.strip_prefix("./").unwrap_or(raw));
        let extension = image_extension(path)
            .ok_or("only PNG, JPEG, WebP, and SVG project images can be previewed")?;
        let context = context();
        let project = self.roots.project.bind().map_err(|_| invalid)?;
        let home = self.roots.home.bind().map_err(|_| invalid)?;
        let protection = Protection::capture(&project, &home, &context)
            .map_err(|_| "project image is protected")?;
        let bytes = read_verified(&project, &home, path, &protection, &context, |file, _| {
            let mut bytes = Vec::new();
            file.take(IMAGE_MAX_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(file_error)?;
            context.check_active()?;
            Ok(bytes)
        })
        .map_err(|_| "project image was not found or could not be read")?;
        if bytes.len() as u64 > IMAGE_MAX_BYTES {
            return Err("project image exceeds the 4 MiB preview limit");
        }
        if !image_matches(&extension, &bytes) {
            return Err("project image content does not match its file extension");
        }
        Ok(bytes)
    }
}

fn context() -> ToolContext {
    ToolContext::new(
        1024,
        Duration::ZERO,
        false,
        ApprovedScope::new("preview:project").expect("static scope"),
    )
    .expect("bounded preview context")
    .with_control(
        CancellationToken::new(),
        Instant::now() + Duration::from_secs(5),
    )
}

fn safe(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

fn hidden(name: &str) -> bool {
    name.starts_with('.')
        || ["node_modules", "target", "dist", "vendor"]
            .iter()
            .any(|hidden| name.eq_ignore_ascii_case(hidden))
}
