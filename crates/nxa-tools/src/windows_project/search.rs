//! Bounded literal project search using the same handle-bound read checks
//! as `host_read`; PowerShell and ambient filesystem reads are not involved.

use std::io::{Read, Seek, SeekFrom};

use nxa_core::{SEARCH_SCAN_ENTRY_LIMIT, SEARCH_TOTAL_READ_BYTES};

use crate::contract::{SEARCH_READ_BUDGET_STOP, SEARCH_SCAN_BUDGET_STOP};

use super::*;

pub fn windows_workspace_search_tool(
    root: &Path,
    settings: &ToolsSettings,
) -> Result<ToolRegistration, AgentError> {
    windows_workspace_search_tool_with_budgets(
        root,
        settings,
        SEARCH_SCAN_ENTRY_LIMIT,
        SEARCH_TOTAL_READ_BYTES,
    )
}

/// Search with explicit search-wide budgets. Production passes the shared
/// constants; tests use smaller values to exercise both stops.
#[doc(hidden)]
pub fn windows_workspace_search_tool_with_budgets(
    root: &Path,
    settings: &ToolsSettings,
    scan_entries: usize,
    total_read_bytes: u64,
) -> Result<ToolRegistration, AgentError> {
    settings
        .validate()
        .map_err(|_| error(ErrorCategory::InvalidInput, "tools settings are invalid"))?;
    let spec = ToolSpec::new(
        ToolId::new("host_search", M0_REVISION).expect("static tool identity"),
        "Search UTF-8 text for a case-sensitive literal in a project-relative directory tree or single file. Use . for the whole project root. Returns paths relative to the searched directory (the file name when searching a file) and line numbers. Protected paths, reparse points and hard-linked files are unavailable. A truncated result is not exhaustive.",
        SEARCH_SCHEMA,
    )?;
    Ok(ToolRegistration::read(Arc::new(ProjectSearch {
        roots: bind_roots(root, &profile()?, true)?,
        scan_entries,
        total_read_bytes,
        file_bytes: settings.search_file_bytes as usize,
        spec,
    })))
}

struct ProjectSearch {
    roots: Roots,
    scan_entries: usize,
    total_read_bytes: u64,
    file_bytes: usize,
    spec: ToolSpec,
}

impl ToolPort for ProjectSearch {
    fn describe(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn execute(&self, call: &ToolCall, context: &ToolContext) -> ToolOutcome {
        match self.run(call, context, self.scan_entries, self.total_read_bytes) {
            Ok((content, truncated)) => ToolOutcome::from_bounded_content(
                ExecutionStatus::Succeeded,
                EffectState::KnownNotApplied,
                Evidence::HostObserved,
                content,
                truncated,
            )
            .unwrap_or_else(|_| failure(ErrorCategory::ToolFailure)),
            Err(error) => failure(error.category()),
        }
    }
}

struct ScanState {
    output: String,
    read_bytes: u64,
    truncated: bool,
}

enum ScanFileOutcome {
    Continue,
    ReadBudget,
    OutputFull,
}

impl ProjectSearch {
    fn run(
        &self,
        call: &ToolCall,
        context: &ToolContext,
        scan_entries: usize,
        total_read_bytes: u64,
    ) -> Result<(String, bool), AgentError> {
        let args: serde_json::Value =
            serde_json::from_str(call.args().as_str()).map_err(|_| invalid_arguments())?;
        let args = args
            .as_object()
            .filter(|args| args.len() == 2)
            .ok_or_else(invalid_arguments)?;
        let get = |key| {
            args.get(key)
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(invalid_arguments)
        };
        let raw = get("path")?;
        let path = Path::new(if raw == "." { "" } else { raw });
        let query = get("query")?;
        context.check_active()?;
        let project = self.roots.project.bind()?;
        let home = self.roots.home.bind()?;
        let protection = Protection::capture(&project, &home, context)?;
        if protection.blocks_path(path) {
            return Err(denied());
        }
        let mut state = ScanState {
            output: String::new(),
            read_bytes: total_read_bytes,
            truncated: false,
        };
        let base_handle = match project.open_directory(path) {
            Ok(handle) => handle,
            Err(directory_error) => {
                let Ok(file) = project.open_file(path) else {
                    return Err(file_error(directory_error));
                };
                let actual = file.actual_path().map_err(file_error)?;
                drop(file);
                let relative = actual
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(|name| name.replace('\\', "/"))
                    .ok_or_else(denied)?;
                match self.scan_file(
                    &project,
                    &home,
                    &protection,
                    path,
                    &actual,
                    &relative,
                    query,
                    context,
                    &mut state,
                )? {
                    ScanFileOutcome::ReadBudget => {
                        state.output.push_str(SEARCH_READ_BUDGET_STOP);
                        state.truncated = true;
                    }
                    ScanFileOutcome::Continue | ScanFileOutcome::OutputFull => {}
                }
                return Ok((state.output, state.truncated));
            }
        };
        let base = base_handle.actual_path().map_err(file_error)?;
        if protection.blocks(&base, base_handle.identity()) {
            return Err(denied());
        }
        let mut pending = vec![base.clone()];
        let mut remaining = scan_entries;
        let mut stop = None;
        'search: while let Some(path) = pending.pop() {
            context.check_active()?;
            if remaining == 0 {
                stop = Some(SEARCH_SCAN_BUDGET_STOP);
                break;
            }
            if state.read_bytes == 0 {
                stop = Some(SEARCH_READ_BUDGET_STOP);
                break;
            }
            let mut directory = project.open_directory(&path).map_err(file_error)?;
            let mut listing = directory.list(remaining).map_err(file_error)?;
            let protection = Protection::capture(&project, &home, context)?;
            if directory.actual_path().map_err(file_error)? != path
                || protection.blocks(&path, directory.identity())
            {
                return Err(denied());
            }
            let scan_exhausted = listing.truncated;
            state.truncated |= scan_exhausted;
            remaining -= listing.scanned;
            listing.entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
            for entry in listing.entries {
                context.check_active()?;
                if !entry
                    .name
                    .to_str()
                    .is_some_and(|name| !name.chars().any(char::is_control))
                {
                    continue;
                }
                let entry_path = path.join(&entry.name);
                if protection.blocks_path(&entry_path) {
                    continue;
                }
                if entry.is_dir {
                    pending.push(entry_path);
                    continue;
                }
                if state.read_bytes == 0 {
                    stop = Some(SEARCH_READ_BUDGET_STOP);
                    break 'search;
                }
                let relative = entry_path
                    .strip_prefix(&base)
                    .map_err(|_| denied())?
                    .to_str()
                    .ok_or_else(denied)?
                    .replace('\\', "/");
                let outcome = self.scan_file(
                    &project,
                    &home,
                    &protection,
                    &entry_path,
                    &entry_path,
                    &relative,
                    query,
                    context,
                    &mut state,
                );
                match outcome {
                    Ok(ScanFileOutcome::Continue) => {}
                    Ok(ScanFileOutcome::ReadBudget) => {
                        stop = Some(SEARCH_READ_BUDGET_STOP);
                        break 'search;
                    }
                    Ok(ScanFileOutcome::OutputFull) => {
                        return Ok((state.output, state.truncated));
                    }
                    Err(error)
                        if matches!(
                            error.category(),
                            ErrorCategory::Cancelled | ErrorCategory::Timeout
                        ) =>
                    {
                        return Err(error);
                    }
                    Err(_) => continue,
                }
            }
            if scan_exhausted {
                stop = Some(SEARCH_SCAN_BUDGET_STOP);
                break;
            }
        }
        if let Some(marker) = stop {
            state.output.push_str(marker);
            state.truncated = true;
        }
        Ok((state.output, state.truncated))
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_file(
        &self,
        project: &BoundRoot,
        home: &BoundRoot,
        protection: &Protection,
        file_path: &Path,
        expected_actual: &Path,
        relative: &str,
        query: &str,
        context: &ToolContext,
        state: &mut ScanState,
    ) -> Result<ScanFileOutcome, AgentError> {
        if state.read_bytes == 0 {
            return Ok(ScanFileOutcome::ReadBudget);
        }
        let limit = (self.file_bytes as u64 + 1).min(state.read_bytes);
        let read_bytes = &mut state.read_bytes;
        let result = read_verified(
            project,
            home,
            file_path,
            protection,
            context,
            |file, actual| {
                if actual != expected_actual {
                    return Err(denied());
                }
                let file_size = file.seek(SeekFrom::End(0)).map_err(file_error)?;
                file.seek(SeekFrom::Start(0)).map_err(file_error)?;
                let mut bytes = Vec::new();
                let mut chunk = [0u8; 8192];
                while (bytes.len() as u64) < limit {
                    context.check_active()?;
                    let length = chunk
                        .len()
                        .min(usize::try_from(limit - bytes.len() as u64).unwrap_or(usize::MAX));
                    let count = file.read(&mut chunk[..length]).map_err(file_error)?;
                    if count == 0 {
                        break;
                    }
                    *read_bytes -= count as u64;
                    bytes.extend_from_slice(&chunk[..count]);
                }
                Ok((bytes, file_size))
            },
        );
        let (mut bytes, file_size) = result?;
        context.check_active()?;
        let partial = bytes.len() as u64 == limit;
        let stopped_by_total =
            state.read_bytes == 0 && limit < self.file_bytes as u64 + 1 && file_size > limit;
        state.truncated |= partial;
        bytes.truncate(self.file_bytes);
        // A byte-limited cut can end inside a UTF-8 code point.
        let text = match std::str::from_utf8(&bytes) {
            Ok(text) => text,
            Err(error) if partial && error.error_len().is_none() => {
                std::str::from_utf8(&bytes[..error.valid_up_to()]).expect("valid prefix")
            }
            Err(_) => {
                return Ok(if stopped_by_total {
                    ScanFileOutcome::ReadBudget
                } else {
                    ScanFileOutcome::Continue
                });
            }
        };
        if text.contains('\0') {
            return Ok(if stopped_by_total {
                ScanFileOutcome::ReadBudget
            } else {
                ScanFileOutcome::Continue
            });
        }
        for (index, line) in text.lines().enumerate() {
            context.check_active()?;
            if !line.contains(query) {
                continue;
            }
            let prefix = format!("{relative}:{}:", index + 1);
            if state.output.len() + prefix.len() + line.len() + 1 > context.output_budget_bytes() {
                state.truncated = true;
                return Ok(ScanFileOutcome::OutputFull);
            }
            state.output.push_str(&prefix);
            state.output.push_str(line);
            state.output.push('\n');
        }
        Ok(if stopped_by_total {
            ScanFileOutcome::ReadBudget
        } else {
            ScanFileOutcome::Continue
        })
    }
}
