use super::*;

pub(super) fn callback_payload(
    capability: &'static str,
    binding: &Binding,
    session: Option<&SessionId>,
    run: Option<&RunId>,
) -> Value {
    let mut value = json!({
        "v": 1,
        "op": capability,
        "principal": binding.principal.as_str(),
        "installation": binding.installation.as_str(),
        "connection": binding.connection.as_str(),
        "epoch": binding.epoch,
        "project": binding.project.as_str(),
        "model": binding.model.as_str(),
    });
    let object = value
        .as_object_mut()
        .expect("callback payload is an object");
    if let Some(session) = session {
        object.insert("session".into(), Value::String(session.as_str().to_owned()));
    }
    if let Some(run) = run {
        object.insert("run".into(), Value::String(run.as_str().to_owned()));
    }
    value
}
pub(super) fn request_budget() -> Value {
    json!({"items": REQUEST_ITEMS, "bytes": REQUEST_BYTES, "tokens": REQUEST_TOKENS})
}
pub(super) fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    let start = START.get_or_init(Instant::now);
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}
pub(super) fn valid_bounded_text(value: &str, max_bytes: usize) -> bool {
    !value.is_empty() && value.len() <= max_bytes && !value.chars().any(char::is_control)
}
pub(super) fn valid_identifier(value: &str) -> bool {
    valid_bounded_text(value, MAX_IDENTIFIER_BYTES)
}
pub(super) fn bounded_content(value: &str, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && !value
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
}
pub(super) fn outcome_name(outcome: RunOutcome) -> &'static str {
    match outcome {
        RunOutcome::Completed => "completed",
        RunOutcome::Refused => "refused",
        RunOutcome::Failed => "failed",
        RunOutcome::Cancelled => "cancelled",
        RunOutcome::LimitReached => "limit_reached",
    }
}
pub(super) fn parse_entries_response(
    value: &Value,
    capability: &str,
) -> Result<Vec<PendingEntry>, ()> {
    let object = value.as_object().ok_or(())?;
    if object.len() != 3
        || !object.contains_key("items")
        || object.get("v").and_then(Value::as_u64) != Some(1)
        || object.get("op").and_then(Value::as_str) != Some(capability)
    {
        return Err(());
    }
    let items = object.get("items").and_then(Value::as_array).ok_or(())?;
    if items.len() > MAX_ENTRIES_PER_CALL {
        return Err(());
    }
    let mut entries = Vec::with_capacity(items.len());
    for item in items {
        let entry = item.as_object().ok_or(())?;
        if entry.len() != 6
            || [
                "kind",
                "key",
                "revision",
                "content",
                "priority",
                "expires_in_ms",
            ]
            .iter()
            .any(|field| !entry.contains_key(*field))
        {
            return Err(());
        }
        let kind = match entry.get("kind").and_then(Value::as_str) {
            Some("memory") => ContributionKind::Memory,
            Some("document") => ContributionKind::Document,
            Some("reference") => ContributionKind::Reference,
            Some("tool_evidence") => ContributionKind::ToolEvidence,
            Some("summary_proposal") => ContributionKind::SummaryProposal,
            _ => return Err(()),
        };
        let key = entry.get("key").and_then(Value::as_str).ok_or(())?;
        if !valid_identifier(key) {
            return Err(());
        }
        let revision = entry.get("revision").and_then(Value::as_u64).ok_or(())?;
        if revision == 0 {
            return Err(());
        }
        let content = entry.get("content").and_then(Value::as_str).ok_or(())?;
        if !bounded_content(content, MAX_CONTRIBUTION_CONTENT_BYTES) {
            return Err(());
        }
        let priority = entry
            .get("priority")
            .and_then(Value::as_u64)
            .and_then(|value| u8::try_from(value).ok())
            .ok_or(())?;
        let expires_in_ms = entry
            .get("expires_in_ms")
            .and_then(Value::as_u64)
            .filter(|value| (1..=MAX_TTL_MS).contains(value))
            .ok_or(())?;
        entries.push(PendingEntry {
            kind,
            key: key.to_owned(),
            revision,
            content: content.to_owned(),
            priority,
            expires_in_ms,
        });
    }
    Ok(entries)
}
pub(super) fn admit_entries(
    store: &mut ContributionStore,
    entries: &[PendingEntry],
    attribution: &Attribution,
    now_ms: u64,
) -> Result<(), ()> {
    for entry in entries {
        let expires_at_ms = now_ms.saturating_add(entry.expires_in_ms);
        if expires_at_ms <= now_ms {
            continue;
        }
        let authority = ContributionAuthority::engine(attribution.clone(), Trust::Untrusted);
        let draft = ContributionDraft {
            kind: entry.kind,
            key: entry.key.clone(),
            revision: entry.revision,
            content: entry.content.clone(),
            priority: entry.priority,
            expires_at_ms,
        };
        match store.admit(authority, draft, now_ms) {
            Ok(_) | Err(ContributionError::Expired | ContributionError::Limit) => {}
            Err(_) => return Err(()),
        }
    }
    Ok(())
}
pub(super) fn parse_skill_response(value: &Value) -> Result<SkillContribution, ()> {
    let object = value.as_object().ok_or(())?;
    if object.get("v").and_then(Value::as_u64) != Some(1)
        || object.get("op").and_then(Value::as_str) != Some(CAP_SKILL)
        || object.keys().any(|key| {
            !matches!(
                key.as_str(),
                "v" | "op" | "instructions" | "skill" | "expires_in_ms"
            )
        })
    {
        return Err(());
    }
    let expires_in_ms = match object.get("expires_in_ms") {
        None => DEFAULT_SKILL_TTL_MS,
        Some(value) => value
            .as_u64()
            .filter(|value| (1..=MAX_TTL_MS).contains(value))
            .ok_or(())?,
    };
    let instructions = match object.get("instructions") {
        None => None,
        Some(value) => {
            let text = value.as_str().ok_or(())?;
            if !bounded_content(text, MAX_INSTRUCTIONS_BYTES) {
                return Err(());
            }
            Some(text.to_owned())
        }
    };
    let skill = match object.get("skill") {
        None => None,
        Some(value) => {
            let item = value.as_object().ok_or(())?;
            if item.len() != 2 || !item.contains_key("id") || !item.contains_key("body") {
                return Err(());
            }
            let id = item.get("id").and_then(Value::as_str).ok_or(())?;
            let id = SkillId::parse(id).map_err(|_| ())?;
            let body = item.get("body").and_then(Value::as_str).ok_or(())?;
            if !bounded_content(body, MAX_SKILL_BODY_BYTES) {
                return Err(());
            }
            Some((id.to_string(), body.to_owned()))
        }
    };
    if instructions.is_none() && skill.is_none() {
        return Err(());
    }
    Ok(SkillContribution {
        instructions,
        skill,
        expires_in_ms,
    })
}
pub(super) fn admit_skill(
    store: &mut ContributionStore,
    contribution: &SkillContribution,
    attribution: &Attribution,
    now_ms: u64,
) -> Result<(), ()> {
    let expires_at_ms = now_ms.saturating_add(contribution.expires_in_ms);
    if expires_at_ms <= now_ms {
        return Err(());
    }
    if let Some(text) = &contribution.instructions {
        let authority = ContributionAuthority::engine(attribution.clone(), Trust::Trusted);
        let draft = ContributionDraft {
            kind: ContributionKind::Instructions,
            key: "instructions".into(),
            revision: 1,
            content: text.clone(),
            priority: 0,
            expires_at_ms,
        };
        store.admit(authority, draft, now_ms).map_err(|_| ())?;
    }
    if let Some((id, body)) = &contribution.skill {
        let content = json!({"skill": id, "body": body}).to_string();
        if !bounded_content(&content, MAX_CONTRIBUTION_CONTENT_BYTES) {
            return Err(());
        }
        let key = format!("skill:{id}");
        if !valid_identifier(&key) {
            return Err(());
        }
        let authority = ContributionAuthority::engine(attribution.clone(), Trust::Trusted);
        let draft = ContributionDraft {
            kind: ContributionKind::Instructions,
            key,
            revision: 1,
            content,
            priority: 0,
            expires_at_ms,
        };
        store.admit(authority, draft, now_ms).map_err(|_| ())?;
    }
    Ok(())
}
