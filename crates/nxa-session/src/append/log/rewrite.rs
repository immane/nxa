//! A plan borrows a leased log. Applying it requires an exclusive lease.
use super::*;

type EventVisitor<'a> = dyn FnMut(&str, &Value, &[u8]) -> Result<(), AgentError> + 'a;

pub(in crate::append) struct Plan<'a> {
    log: &'a Log,
    removed: Vec<u64>,
    checkpoint: SessionCheckpoint,
    title: Option<String>,
}

impl Log {
    fn scan(&self, visit: &mut EventVisitor<'_>) -> Result<(), AgentError> {
        let mut input = reader(&self.file, 0);
        let mut buf = Vec::new();
        next(&mut input, &mut buf)?.ok_or_else(invalid)?;
        while let Some(value) = next(&mut input, &mut buf)? {
            let (kind, data) = event(&value)?;
            visit(kind, data, &buf)?;
        }
        if !buf.is_empty() || !self.matches(&private(&self.file)?) {
            return Err(invalid());
        }
        Ok(())
    }
}

impl<'a> Plan<'a> {
    pub(in crate::append) fn build(log: &'a Log, selected: &[u64]) -> Result<Self, AgentError> {
        let mut removed = Vec::new();
        if selected.is_empty() || selected.iter().any(|n| *n == 0 || *n > log.last) {
            return Err(store_error("unknown source sequence"));
        }
        // An input owns its exchange. A provider call block (including
        // reasoning and parallel calls) is indivisible, even across batches.
        let mut exchange = false;
        let mut group = None;
        let mut deleting = false;
        let mut pending: Vec<(String, String)> = Vec::new();
        let mut last = 0;
        let mut affected = HashSet::new();
        let mut messages = Vec::new();
        let mut title = None;
        let mut budget = 0usize;
        while last < log.last {
            for source in log.page(last, SOURCE_PAGE_SIZE)? {
                let seq = source.sequence();
                let item = source.item();
                let run = source.run();
                let starts = item.starts_exchange();
                if seq == 1 && !starts {
                    return Err(invalid());
                }
                if starts {
                    exchange = selected.contains(&seq)
                }
                let tool = matches!(
                    item,
                    ModelContextItem::AssistantCall { .. }
                        | ModelContextItem::AssistantDeniedCall { .. }
                        | ModelContextItem::ToolResult { .. }
                        | ModelContextItem::AssistantReasoning { .. }
                );
                if !tool || group.as_ref().is_some_and(|(_, owner)| owner != run) {
                    if !pending.is_empty() {
                        return Err(store_error("incomplete tool dependency group"));
                    }
                    group = None;
                    deleting = false;
                }
                if tool {
                    let (first, _) = group.get_or_insert_with(|| (seq, run.clone()));
                    if !exchange && !deleting && selected.contains(&seq) {
                        removed.extend(*first..seq);
                        deleting = true;
                    }
                    let data = context_item_value(item);
                    if let Some(call) = data.get("call") {
                        let key = string(call)?;
                        let pair = (key, string(&data["provider_ref"])?);
                        if matches!(item, ModelContextItem::ToolResult { .. }) {
                            let i = pending
                                .iter()
                                .position(|p| p == &pair)
                                .ok_or_else(invalid)?;
                            pending.swap_remove(i);
                        } else if pending.iter().any(|p| p.0 == pair.0) {
                            return Err(invalid());
                        } else {
                            pending.push(pair);
                        }
                    }
                }
                last = seq;
                if exchange || deleting || selected.contains(&seq) {
                    removed.push(seq);
                    affected.insert(run.clone());
                    continue;
                }
                if title.is_none() {
                    title = source.prompt_title();
                }
                if starts {
                    messages.clear();
                    budget = 0;
                }
                let (role, text) = match item {
                    ModelContextItem::UserText(text) => ("user", text.as_str()),
                    ModelContextItem::AssistantText { text, .. } => ("assistant", text.as_str()),
                    _ => continue,
                };
                budget = budget.saturating_add(text.len());
                if budget <= nxa_core::Limits::M0_TEST_TOOL_OUTPUT_BYTES
                    && messages.len() < nxa_core::store::MAX_STORED_MESSAGES
                {
                    messages.push(StoredMessage {
                        source: role.into(),
                        text: text.into(),
                        complete: true,
                    });
                }
            }
        }
        if !pending.is_empty() {
            return Err(store_error("incomplete tool dependency group"));
        }
        // An operation must still have an earlier source in its owning run.
        log.scan(&mut |kind, data, _| {
            if kind == "source_batch" {
                for value in data.as_array().ok_or_else(invalid)? {
                    if removed
                        .binary_search(&number(field(value, "sequence")?)?)
                        .is_err()
                    {
                        affected.remove(
                            &RunId::new(string(field(value, "run")?)?).map_err(|_| invalid())?,
                        );
                    }
                }
            } else if kind != "checkpoint"
                && affected
                    .contains(&RunId::new(string(field(data, "run")?)?).map_err(|_| invalid())?)
            {
                return Err(store_error("selection would orphan tool evidence"));
            }
            Ok(())
        })?;
        let cp = &log.checkpoint;
        let checkpoint = SessionCheckpoint::new(
            cp.session().clone(),
            cp.format_revision(),
            cp.logical_revision().checked_add(1).ok_or_else(invalid)?,
            messages,
            cp.profile(),
        )?;
        Ok(Self {
            log,
            removed,
            checkpoint,
            title,
        })
    }

    pub(in crate::append) fn emit(
        &self,
        entry: &Entry,
        write: &mut dyn FnMut(&[u8]) -> Result<(), AgentError>,
    ) -> Result<(), AgentError> {
        write(&initial(
            entry,
            &encode_event("checkpoint", checkpoint_value(&self.checkpoint))?,
        )?)?;
        let mut high = 0;
        let mut seq = 0u64;
        self.log.scan(&mut |kind, data, raw| {
            match kind {
                "checkpoint" => {}
                "source_batch" => {
                    let mut batch = Vec::new();
                    for source in data.as_array().ok_or_else(invalid)? {
                        let old = number(field(source, "sequence")?)?;
                        if old <= high {
                            continue;
                        }
                        high = old;
                        if self.removed.binary_search(&old).is_err() {
                            seq += 1;
                            let mut value = source.clone();
                            value["sequence"] = json!(seq);
                            batch.push(value);
                        }
                    }
                    if !batch.is_empty() {
                        write(&encode_event(kind, Value::Array(batch))?)?
                    }
                }
                "intent" | "outcome" => write(raw)?,
                _ => return Err(invalid()),
            }
            Ok(())
        })
    }

    #[cfg(unix)]
    pub(in crate::append) fn stage(
        &self,
        path: &host::Location,
        entry: &Entry,
    ) -> Result<(), AgentError> {
        let mut file = host::stage(path)?;
        self.emit(entry, &mut |bytes| file.write_all(bytes).map_err(io_error))?;
        host::finish_stage(file)?;
        let staged = Log::fold(existing(path, false)?, entry.clone())?;
        self.verify_stage(&staged)
    }

    #[cfg(any(unix, windows, test))]
    pub(in crate::append) fn verify_stage(&self, staged: &Log) -> Result<(), AgentError> {
        if staged.last != self.log.last - self.removed.len() as u64
            || staged.checkpoint != self.checkpoint
            || staged.end != staged.stamp.len()
        {
            return Err(invalid());
        }
        self.log.verify_evidence(staged)
    }

    #[cfg(windows)]
    pub(in crate::append) fn removed(&self) -> &[u64] {
        &self.removed
    }

    #[cfg(windows)]
    pub(in crate::append) fn revision(&self) -> u64 {
        self.checkpoint.logical_revision()
    }

    #[cfg(windows)]
    pub(in crate::append) fn title(&mut self) -> Option<String> {
        self.title.take()
    }

    #[cfg(unix)]
    pub(in crate::append) fn check_original(
        &self,
        path: &host::Location,
    ) -> Result<(), AgentError> {
        if !self.log.matches(&private(&existing(path, false)?)?) {
            return Err(store_error("session changed during rewrite"));
        }
        Ok(())
    }
}

#[cfg(any(unix, windows, test))]
impl Log {
    // Compare every retained operation byte for byte, including duplicates.
    pub(in crate::append) fn verify_evidence(&self, staged: &Log) -> Result<(), AgentError> {
        let mut original = reader(&self.file, 0);
        let mut buf = Vec::new();
        next(&mut original, &mut buf)?;
        let mut compare = |expected: Option<&[u8]>| {
            while let Some(value) = next(&mut original, &mut buf)? {
                if matches!(event(&value)?.0, "intent" | "outcome") {
                    return if Some(buf.as_slice()) == expected {
                        Ok(())
                    } else {
                        Err(invalid())
                    };
                }
            }
            if expected.is_some() {
                Err(invalid())
            } else {
                Ok(())
            }
        };
        staged.scan(&mut |kind, _, raw| {
            if matches!(kind, "intent" | "outcome") {
                compare(Some(raw))
            } else {
                Ok(())
            }
        })?;
        compare(None)
    }
}

impl AppendOnlySessionStore {
    #[cfg(unix)]
    fn version(&self, log: &Log) -> String {
        format!("{}:{}", log.entry.generation, log.end)
    }

    pub fn session_metadata_page(
        &self,
        cursor: Option<&SessionCursor>,
        limit: usize,
    ) -> Result<Value, AgentError> {
        let page = self.list_page(cursor, limit)?;
        let mut result = json!({"next_cursor":page.next.map(|c|c.encode())});
        let mut sessions = Vec::with_capacity(page.sessions.len());
        for (meta, project) in page.sessions.iter().zip(page.projects) {
            sessions.push(json!({
                "session": meta.session.as_str(),
                "project": project,
                "logical_revision": meta.logical_revision,
            }));
        }
        result["sessions"] = Value::Array(sessions);
        Ok(result)
    }

    pub fn records(&self, id: &SessionId, after: u64, limit: usize) -> Result<Value, AgentError> {
        #[cfg(unix)]
        self.lookup(id)?.ok_or_else(session_unavailable_error)?;
        self.read(id, |log| {
            let page = log.page(after, limit)?;
            let mut rows = Vec::with_capacity(page.len());
            for source in &page {
                let item = context_item_value(source.item());
                let preview: String = item["text"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .take(96)
                    .flat_map(char::escape_debug)
                    .collect();
                rows.push(json!({
                    "sequence":source.sequence(),"kind":item["kind"],"call":item["call"],
                    "bytes":source.item().payload_bytes(),"preview":preview
                }));
            }
            let next = page
                .last()
                .map(SourceRecord::sequence)
                .filter(|n| *n < log.last);
            let mut result = json!({"version":self.version(log),"next_after":next});
            result["records"] = Value::Array(rows);
            Ok(result)
        })
    }

    /// No version means preview only. Apply always recomputes the plan under lock.
    #[cfg(unix)]
    pub fn delete_records(
        &self,
        id: &SessionId,
        selected: &[u64],
        version: Option<&str>,
    ) -> Result<Value, AgentError> {
        if version.is_some() && self.mode == StoreMode::Inspect {
            return Err(store_error("session store is read-only"));
        }
        let entry = self.lookup(id)?.ok_or_else(session_unavailable_error)?;
        let exclusive = version.is_some() || self.mode == StoreMode::Normal;
        let _lease = self.lease(id, exclusive)?;
        if self.lookup(id)?.as_ref() != Some(&entry) {
            return Err(invalid());
        }
        let log = Log::fold(self.body(id, false)?, entry)?;
        self.plan_records(&log, selected, version)
    }

    /// Recompute a deletion preview under a shared lease. Even a matching
    /// version is only a precondition for inspection, never write authority.
    #[cfg(windows)]
    pub fn preview_delete(
        &self,
        id: &SessionId,
        selected: &[u64],
        expected_version: Option<&str>,
    ) -> Result<Value, AgentError> {
        self.read(id, |log| self.plan_records(log, selected, expected_version))
    }

    fn prepare_rewrite<'a>(
        &self,
        log: &'a Log,
        selected: &[u64],
        version: Option<&str>,
    ) -> Result<(String, Plan<'a>, Entry), AgentError> {
        let current = self.version(log);
        if version.is_some_and(|v| v != current) {
            return Err(store_error("stale version; preview again"));
        }
        let mut plan = Plan::build(log, selected)?;
        let target = Entry {
            id: log.entry.id.clone(),
            project: log.entry.project.clone(),
            title: plan.title.take(),
            revision: plan.checkpoint.logical_revision(),
            generation: self.index()?.epoch.checked_add(1).ok_or_else(invalid)?,
        };
        Ok((current, plan, target))
    }

    #[cfg(all(windows, test))]
    pub(in crate::append) fn stage_fixture_rewrite(
        &self,
        log: &Log,
        selected: &[u64],
        version: &str,
        directory: &nxa_windows::ntfs::PrivateDirectory,
    ) -> Result<(), AgentError> {
        let (_, plan, target) = self.prepare_rewrite(log, selected, Some(version))?;
        let mut stage = directory.stage_new().map_err(io_error)?;
        plan.emit(&target, &mut |bytes| {
            stage.write_all(bytes).map_err(io_error)
        })?;
        let name = std::ffi::OsStr::new("events.new");
        let published = stage.publish_new(name).map_err(io_error)?;
        let stream = directory.open_stream(name).map_err(io_error)?;
        if stream.stamp().map_err(io_error)?.identity() != published.identity() {
            return Err(invalid());
        }
        let staged = Log::fold(host::DataFile::new(stream), target)?;
        plan.verify_stage(&staged)
    }

    fn plan_records(
        &self,
        log: &Log,
        selected: &[u64],
        version: Option<&str>,
    ) -> Result<Value, AgentError> {
        let (current, plan, target) = self.prepare_rewrite(log, selected, version)?;
        let mut bytes = 0u64;
        plan.emit(&target, &mut |data| {
            bytes = bytes.checked_add(data.len() as u64).ok_or_else(invalid)?;
            Ok(())
        })?;
        #[cfg(unix)]
        let applied = version.is_some();
        #[cfg(windows)]
        let applied = false;
        #[cfg(unix)]
        if applied {
            self.publish_change(
                &log.entry.id,
                Some(&log.entry),
                Some(target),
                None,
                None,
                Some(&plan),
            )?;
        }
        Ok(
            json!({"version":current,"sequences":plan.removed,"temporary_bytes":bytes,"original_bytes":log.end,"change_bytes":bytes as i64-log.end as i64,"applied":applied}),
        )
    }
}
