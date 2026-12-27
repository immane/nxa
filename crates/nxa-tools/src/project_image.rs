//! Bounded, descriptor-relative reads for Web project browsing and image previews.

use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};

use nxa_permissions::DirectoryPolicy;

use crate::contract::{
    BROWSE_RESULT_LIMIT, BROWSE_SCAN_LIMIT, IMAGE_MAX_BYTES, MAX_PATH_LEN, MAX_QUERY_LEN,
    image_extension, image_matches,
};
use crate::fs_access::BoundRoot;

/// One bounded directory browse result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectBrowse {
    /// Relative names paired with whether each entry is a directory.
    pub entries: Vec<(String, bool)>,
    /// True when the scan or result limit hid additional entries.
    pub truncated: bool,
}

/// Lists directory entries and reads supported images under one pinned project root.
pub struct ProjectImageReader {
    root: BoundRoot,
    policy: DirectoryPolicy,
}

impl ProjectImageReader {
    /// Binds an already admitted canonical directory without accepting a new target.
    pub fn bind(root: &Path) -> Option<Self> {
        let policy = DirectoryPolicy::new(root).ok()?;
        let bound = BoundRoot::open(root).ok()?;
        if policy.root() != root || bound.path() != root {
            return None;
        }
        Some(Self {
            root: bound,
            policy,
        })
    }

    /// Lists relative names without following links or opening file contents.
    pub fn browse(&self, directory: &str, query: &str) -> Option<ProjectBrowse> {
        use rustix::fs::{Dir, FileType};

        let safe = |text: &str| {
            !text.chars().any(|c| {
                c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
        };
        let hidden = |name: &str| {
            name.starts_with('.') || matches!(name, "node_modules" | "target" | "dist" | "vendor")
        };
        if directory.len() > MAX_PATH_LEN
            || query.len() > MAX_QUERY_LEN
            || !safe(directory)
            || !safe(query)
        {
            return None;
        }
        if !directory.is_empty() && directory.split('/').any(|p| p.is_empty() || hidden(p)) {
            return None;
        }
        let relative = Path::new(directory);
        if !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            return None;
        }
        let path = self.policy.root().join(relative);
        if self.policy.is_protected(&path) {
            return None;
        }
        let fd = self.root.open_directory(&path).ok()?;
        let query = query.to_lowercase();
        let mut results = Vec::new();
        let mut truncated = false;
        if query.is_empty() {
            let entries = Dir::read_from(&fd).ok()?;
            for (index, entry) in entries.enumerate() {
                if index >= BROWSE_SCAN_LIMIT {
                    truncated = true;
                    break;
                }
                let Ok(entry) = entry else {
                    continue;
                };
                let Some(name) = entry.file_name().to_str().ok() else {
                    continue;
                };
                if hidden(name) || !safe(name) {
                    continue;
                }
                let is_dir = match entry.file_type() {
                    FileType::Directory => true,
                    FileType::RegularFile => false,
                    _ => continue,
                };
                if !self.policy.is_protected(&path.join(name)) {
                    results.push((name.to_owned(), is_dir));
                }
            }
        } else {
            let mut pending = vec![(path.clone(), String::new())];
            let mut visited = 0usize;
            while let Some((directory, prefix)) = pending.pop() {
                if visited >= BROWSE_SCAN_LIMIT {
                    truncated = true;
                    break;
                }
                let Ok(directory_fd) = self.root.open_directory(&directory) else {
                    continue;
                };
                let Ok(entries) = Dir::read_from(&directory_fd) else {
                    continue;
                };
                for entry in entries {
                    if visited >= BROWSE_SCAN_LIMIT {
                        truncated = true;
                        break;
                    }
                    visited += 1;
                    let Ok(entry) = entry else {
                        continue;
                    };
                    let Some(name) = entry.file_name().to_str().ok() else {
                        continue;
                    };
                    if hidden(name) || !safe(name) {
                        continue;
                    }
                    let display = if prefix.is_empty() {
                        name.to_owned()
                    } else {
                        format!("{prefix}/{name}")
                    };
                    if display.len() > MAX_PATH_LEN {
                        continue;
                    }
                    let child = directory.join(name);
                    if self.policy.is_protected(&child) {
                        continue;
                    }
                    let is_dir = match entry.file_type() {
                        FileType::Directory => true,
                        FileType::RegularFile => false,
                        _ => continue,
                    };
                    if name.to_lowercase().contains(&query) {
                        results.push((display.clone(), is_dir));
                    }
                    if is_dir {
                        pending.push((child, display));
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

    /// Returns bounded bytes for a regular image in this project, or a static
    /// diagnostic when no preview is available. SVG bytes are untrusted and
    /// must only be decoded in an image context.
    pub fn read(&self, raw: &str) -> Result<Vec<u8>, &'static str> {
        let invalid = "image path is invalid";
        if raw.is_empty() || raw.len() > MAX_PATH_LEN || raw.chars().any(char::is_control) {
            return Err(invalid);
        }
        let path = Path::new(raw);
        let relative = if path.is_absolute() {
            path.strip_prefix(self.policy.root()).map_err(|_| invalid)?
        } else {
            path.strip_prefix(".").unwrap_or(path)
        };
        if !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            return Err(invalid);
        }
        let extension = image_extension(relative)
            .ok_or("only PNG, JPEG, WebP, and SVG project images can be previewed")?;
        let path = self.policy.root().join(relative);
        if self.policy.is_protected(&path) {
            return Err("project image is protected");
        }
        let file = self
            .root
            .open_file(&path)
            .map_err(|_| "project image was not found")?;
        let metadata = file
            .metadata()
            .map_err(|_| "project image metadata is unavailable")?;
        if metadata.nlink() != 1 {
            return Err("linked project images are not supported");
        }
        if metadata.len() > IMAGE_MAX_BYTES {
            return Err("project image exceeds the 4 MiB preview limit");
        }
        let mut bytes = Vec::new();
        file.take(IMAGE_MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "project image could not be read")?;
        if bytes.is_empty() {
            return Err("project image is empty");
        }
        if bytes.len() as u64 > IMAGE_MAX_BYTES {
            return Err("project image exceeds the 4 MiB preview limit");
        }
        if !image_matches(&extension, &bytes) {
            return Err("project image content does not match its file extension");
        }
        Ok(bytes)
    }
}
