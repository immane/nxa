use super::*;

#[cfg(unix)]
pub(super) fn token_entropy() -> std::io::Result<[u8; 16]> {
    use std::io::Read;

    let mut bytes = [0; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}
pub(super) fn random_token() -> Result<String, ControlError> {
    let mut bytes = [0u8; TOKEN_BYTES];
    for chunk in bytes.chunks_mut(16) {
        let part = token_entropy().map_err(|_| ControlError::Unauthorized)?;
        chunk.copy_from_slice(&part[..chunk.len()]);
    }
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}
pub(super) fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ID_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}
pub(super) fn validate_spec(spec: &GrantSpec) -> Result<(), ControlError> {
    if !valid_id(&spec.principal)
        || spec.installation.len() != 64
        || !spec
            .installation
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
        || !valid_id(&spec.project)
        || spec.models.is_empty()
        || spec.models.len() > 16
        || !spec.models.iter().all(|model| valid_id(model))
        || spec.operations.is_empty()
        || spec.max_sessions == 0
        || spec.max_sessions > 32
        || spec.max_runs == 0
        || spec.max_runs > MAX_GRANT_RUNS
        || spec.expires_ms == 0
        || spec.generation == 0
    {
        return Err(ControlError::Invalid);
    }
    Ok(())
}
pub(super) fn authenticated<'a>(
    inner: &'a Inner,
    token: &str,
    installation: &str,
    now_ms: u64,
) -> Result<&'a Grant, ControlError> {
    let grant = inner.grants.get(token).ok_or(ControlError::Unauthorized)?;
    if grant.revoked || grant.spec.installation != installation {
        return Err(ControlError::Unauthorized);
    }
    let floor = inner
        .floors
        .get(&(
            grant.spec.principal.clone(),
            grant.spec.installation.clone(),
        ))
        .copied()
        .unwrap_or(0);
    if grant.spec.generation < floor {
        return Err(ControlError::Unauthorized);
    }
    if !inner.scopes.contains_key(&grant.scope()) {
        return Err(ControlError::Unauthorized);
    }
    if now_ms >= grant.spec.expires_ms {
        return Err(ControlError::Expired);
    }
    Ok(grant)
}
pub(super) fn authorize_locked<'a>(
    inner: &'a Inner,
    token: &str,
    installation: &str,
    operation: Operation,
    now_ms: u64,
) -> Result<&'a Grant, ControlError> {
    let grant = authenticated(inner, token, installation, now_ms)?;
    if !grant.spec.operations.contains(&operation) {
        return Err(ControlError::Forbidden);
    }
    Ok(grant)
}
pub(super) fn authorize_mut<'a>(
    inner: &'a mut Inner,
    token: &str,
    installation: &str,
    operation: Operation,
    now_ms: u64,
) -> Result<&'a mut Grant, ControlError> {
    if !inner.grants.contains_key(token) {
        return Err(ControlError::Unauthorized);
    }
    // Validate through shared logic before taking a mutable borrow.
    authorize_locked(inner, token, installation, operation, now_ms)?;
    Ok(inner.grants.get_mut(token).expect("validated grant exists"))
}
