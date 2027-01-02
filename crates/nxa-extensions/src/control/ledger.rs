use super::*;

pub(super) fn correlation_bytes(correlation: &OperationCorrelation) -> usize {
    correlation.session.as_ref().map_or(0, String::len)
        + correlation.run.as_ref().map_or(0, String::len)
}
pub(super) fn receipt_base_bytes(
    operation_id: &str,
    digest: &[u8; 32],
    correlation: &OperationCorrelation,
) -> usize {
    operation_id.len() + digest.len() + correlation_bytes(correlation) + 96
}
pub(super) fn finished_receipt_bytes(
    operation_id: &str,
    digest: &[u8; 32],
    correlation: &OperationCorrelation,
    status: u16,
    body: usize,
) -> usize {
    receipt_base_bytes(operation_id, digest, correlation)
        .saturating_add(body)
        .saturating_add(if status == 202 && correlation.run.is_none() {
            RECEIPT_CORRELATION_RESERVE.saturating_sub(correlation_bytes(correlation))
        } else {
            0
        })
}
pub(super) fn receipt_bytes_for(
    operation_id: &str,
    digest: &[u8; 32],
    correlation: &OperationCorrelation,
    state: &ReceiptState,
) -> usize {
    let base = receipt_base_bytes(operation_id, digest, correlation);
    match state {
        ReceiptState::Pending => base
            .saturating_add(
                RECEIPT_CORRELATION_RESERVE.saturating_sub(correlation_bytes(correlation)),
            )
            .saturating_add(RECEIPT_RESPONSE_RESERVE),
        ReceiptState::Finished { status, body } => {
            finished_receipt_bytes(operation_id, digest, correlation, *status, body.len())
        }
        ReceiptState::Interrupted | ReceiptState::Reconciled { .. } => base,
    }
}
pub(super) fn receipt_inspection(state: &ReceiptState) -> ReceiptInspection {
    match state {
        ReceiptState::Pending => ReceiptInspection::Pending,
        ReceiptState::Finished { status, .. } => ReceiptInspection::Finished { status: *status },
        ReceiptState::Interrupted => ReceiptInspection::Interrupted,
        ReceiptState::Reconciled { outcome } => ReceiptInspection::Reconciled { outcome: *outcome },
    }
}
#[cfg(not(unix))]
pub(super) fn sync_directory(_path: &Path) -> Result<(), ControlError> {
    Err(ControlError::Storage)
}
pub(super) fn exact_path_equal(left: &Path, right: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        left.as_os_str().as_bytes() == right.as_os_str().as_bytes()
    }
    #[cfg(not(unix))]
    {
        left.as_os_str() == right.as_os_str()
    }
}
pub(super) fn correlation_json(correlation: &OperationCorrelation) -> Value {
    let mut value = Map::new();
    if let Some(session) = &correlation.session {
        value.insert("session".to_owned(), json!(session));
    }
    if let Some(run) = &correlation.run {
        value.insert("run".to_owned(), json!(run));
    }
    Value::Object(value)
}
pub(super) fn open_ledger(directory: &Path) -> Result<(Inner, LedgerStore), ControlError> {
    let metadata = fs::symlink_metadata(directory).map_err(|_| ControlError::Storage)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(ControlError::Storage);
    }
    let canonical = fs::canonicalize(directory).map_err(|_| ControlError::Storage)?;
    if !exact_path_equal(&canonical, directory) {
        return Err(ControlError::Storage);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o7777 != 0o700 {
            return Err(ControlError::Storage);
        }
    }
    #[cfg(not(unix))]
    {
        return Err(ControlError::Storage);
    }
    let lock_path = directory.join("control.lock");
    let mut lock_options = OpenOptions::new();
    lock_options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        lock_options.mode(0o600);
    }
    let lock = lock_options
        .open(&lock_path)
        .map_err(|_| ControlError::Storage)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let lock_owner = lock.metadata().map_err(|_| ControlError::Storage)?;
        if lock_owner.uid() != metadata.uid() {
            drop(lock);
            let _ = fs::remove_file(&lock_path);
            return Err(ControlError::Storage);
        }
    }
    let store = LedgerStore {
        directory: directory.to_path_buf(),
        lock_path,
        _lock: lock,
    };
    let ledger_path = directory.join("receipts.v1.json");
    match fs::symlink_metadata(&ledger_path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink()
                || !metadata.is_file()
                || metadata.len() > MAX_LEDGER_BYTES as u64
            {
                return Err(ControlError::Storage);
            }
            let mut text = String::new();
            File::open(&ledger_path)
                .and_then(|mut file| file.read_to_string(&mut text))
                .map_err(|_| ControlError::Storage)?;
            let value = nxa_validation::parse_document_object(&text, MAX_LEDGER_BYTES)
                .map_err(|_| ControlError::Storage)?;
            let inner = parse_ledger(&value, true)?;
            Ok((inner, store))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok((
            Inner {
                grants: HashMap::new(),
                floors: HashMap::new(),
                scopes: HashMap::new(),
                now_ms: 0,
                clock_high_water_ms: 0,
                store: None,
                degraded: false,
                #[cfg(any(test, feature = "test-hooks"))]
                fail_write: None,
                #[cfg(any(test, feature = "test-hooks"))]
                write_attempts: 0,
                #[cfg(any(test, feature = "test-hooks"))]
                fail_write_at: None,
            },
            store,
        )),
        Err(_) => Err(ControlError::Storage),
    }
}
pub(super) fn closed_object<'a>(
    value: &'a Value,
    allowed: &[&str],
) -> Result<&'a Map<String, Value>, ControlError> {
    let object = value.as_object().ok_or(ControlError::Storage)?;
    if object.len() != allowed.len() || !object.keys().all(|key| allowed.contains(&key.as_str())) {
        return Err(ControlError::Storage);
    }
    Ok(object)
}
pub(super) fn required_string(
    object: &Map<String, Value>,
    key: &str,
) -> Result<String, ControlError> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or(ControlError::Storage)
}
pub(super) fn required_u64(object: &Map<String, Value>, key: &str) -> Result<u64, ControlError> {
    object
        .get(key)
        .and_then(Value::as_u64)
        .ok_or(ControlError::Storage)
}
pub(super) fn required_u32(object: &Map<String, Value>, key: &str) -> Result<u32, ControlError> {
    u32::try_from(required_u64(object, key)?).map_err(|_| ControlError::Storage)
}
pub(super) fn optional_string(
    object: &Map<String, Value>,
    key: &str,
) -> Result<Option<String>, ControlError> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(ControlError::Storage),
    }
}
pub(super) fn parse_ledger(value: &Value, reopened: bool) -> Result<Inner, ControlError> {
    let document = closed_object(
        value,
        &["version", "clock_high_water_ms", "floors", "scopes"],
    )?;
    if required_u64(document, "version")? != 1 {
        return Err(ControlError::Storage);
    }
    let high_water = required_u64(document, "clock_high_water_ms")?;
    let mut floors = HashMap::new();
    let floor_values = document
        .get("floors")
        .and_then(Value::as_array)
        .ok_or(ControlError::Storage)?;
    if floor_values.len() > MAX_FLOORS {
        return Err(ControlError::Storage);
    }
    for floor in floor_values {
        let floor = closed_object(floor, &["principal", "installation", "generation"])?;
        let principal = required_string(floor, "principal")?;
        let installation = required_string(floor, "installation")?;
        let generation = required_u64(floor, "generation")?;
        if !valid_id(&principal)
            || !valid_installation(&installation)
            || generation == 0
            || floors
                .insert((principal, installation), generation)
                .is_some()
        {
            return Err(ControlError::Storage);
        }
    }
    let mut scopes = HashMap::new();
    let scope_values = document
        .get("scopes")
        .and_then(Value::as_array)
        .ok_or(ControlError::Storage)?;
    if scope_values.len() > MAX_SCOPES {
        return Err(ControlError::Storage);
    }
    let mut receipt_total = 0usize;
    for scope in scope_values {
        let object = closed_object(
            scope,
            &[
                "principal",
                "installation",
                "generation",
                "project",
                "models",
                "allowed_operations",
                "max_sessions",
                "max_runs",
                "expires_ms",
                "expired_operations",
                "receipts",
            ],
        )?;
        let principal = required_string(object, "principal")?;
        let installation = required_string(object, "installation")?;
        let generation = required_u64(object, "generation")?;
        let project = required_string(object, "project")?;
        let models = required_string_array(object, "models")?;
        let operation_names = required_string_array(object, "allowed_operations")?;
        let mut operations = BTreeSet::new();
        for name in &operation_names {
            let operation = Operation::parse(name).ok_or(ControlError::Storage)?;
            if !operations.insert(operation) {
                return Err(ControlError::Storage);
            }
        }
        let spec = GrantSpec {
            principal,
            installation,
            generation,
            project,
            models,
            operations,
            max_sessions: required_u32(object, "max_sessions")?,
            max_runs: required_u32(object, "max_runs")?,
            expires_ms: required_u64(object, "expires_ms")?,
        };
        validate_spec(&spec).map_err(|_| ControlError::Storage)?;
        let key = OperationScope::from_spec(&spec);
        if scopes.contains_key(&key) {
            return Err(ControlError::Storage);
        }
        let floor = floors
            .get(&(spec.principal.clone(), spec.installation.clone()))
            .copied()
            .ok_or(ControlError::Storage)?;
        if floor < spec.generation {
            return Err(ControlError::Storage);
        }
        let filter_value = required_string(object, "expired_operations")?;
        let expired_operations = ExpiredOperations::from_hex(&filter_value)?;
        let receipt_values = object
            .get("receipts")
            .and_then(Value::as_array)
            .ok_or(ControlError::Storage)?;
        if receipt_values.len() > MAX_RECEIPTS {
            return Err(ControlError::Storage);
        }
        let mut receipts = Vec::with_capacity(receipt_values.len());
        for receipt in receipt_values {
            let object = receipt.as_object().ok_or(ControlError::Storage)?;
            for key in object.keys() {
                let allowed = matches!(
                    key.as_str(),
                    "id" | "digest"
                        | "created_ms"
                        | "resolved_ms"
                        | "state"
                        | "status"
                        | "reconcile_outcome"
                        | "correlation"
                );
                if !allowed {
                    return Err(ControlError::Storage);
                }
            }
            let operation_id = required_string(object, "id")?;
            if !valid_id(&operation_id) {
                return Err(ControlError::Storage);
            }
            let digest = hex_decode(&required_string(object, "digest")?, 32)?;
            let mut digest_array = [0u8; 32];
            digest_array.copy_from_slice(&digest);
            let created_ms = required_u64(object, "created_ms")?;
            let resolved_ms = match object.get("resolved_ms") {
                None => None,
                Some(value) => Some(value.as_u64().ok_or(ControlError::Storage)?),
            };
            if created_ms > high_water || resolved_ms.is_some_and(|resolved| resolved > high_water)
            {
                return Err(ControlError::Storage);
            }
            let state_name = required_string(object, "state")?;
            let correlation =
                parse_correlation(object.get("correlation").ok_or(ControlError::Storage)?)?;
            let state = match state_name.as_str() {
                "pending" => {
                    if object.contains_key("status") || object.contains_key("reconcile_outcome") {
                        return Err(ControlError::Storage);
                    }
                    if reopened {
                        ReceiptState::Interrupted
                    } else {
                        ReceiptState::Pending
                    }
                }
                "finished" => {
                    if object.contains_key("reconcile_outcome") || resolved_ms.is_none() {
                        return Err(ControlError::Storage);
                    }
                    let status = u16::try_from(required_u64(object, "status")?)
                        .map_err(|_| ControlError::Storage)?;
                    ReceiptState::Finished {
                        status,
                        body: Vec::new(),
                    }
                }
                "interrupted" => {
                    if object.contains_key("status") || object.contains_key("reconcile_outcome") {
                        return Err(ControlError::Storage);
                    }
                    ReceiptState::Interrupted
                }
                "reconciled" => {
                    if object.contains_key("status") || resolved_ms.is_none() {
                        return Err(ControlError::Storage);
                    }
                    let outcome =
                        ReconcileOutcome::parse(&required_string(object, "reconcile_outcome")?)
                            .ok_or(ControlError::Storage)?;
                    ReceiptState::Reconciled { outcome }
                }
                _ => return Err(ControlError::Storage),
            };
            if matches!(state, ReceiptState::Pending | ReceiptState::Interrupted)
                && resolved_ms.is_some()
            {
                return Err(ControlError::Storage);
            }
            if receipts
                .iter()
                .any(|existing: &Receipt| existing.operation_id == operation_id)
            {
                return Err(ControlError::Storage);
            }
            receipts.push(Receipt {
                live_target: None,
                live_operation: None,
                operation_id,
                digest: digest_array,
                created_ms,
                resolved_ms: if reopened && state_name == "pending" {
                    None
                } else {
                    resolved_ms
                },
                state,
                correlation,
            });
        }
        let record = ScopeLedger {
            spec,
            receipts,
            expired_operations,
            recent_expirations: Default::default(),
        };
        if record.receipt_bytes() > MAX_RECEIPT_BYTES {
            return Err(ControlError::Storage);
        }
        receipt_total = receipt_total
            .checked_add(record.receipt_bytes())
            .ok_or(ControlError::Storage)?;
        if receipt_total > MAX_LEDGER_BYTES {
            return Err(ControlError::Storage);
        }
        scopes.insert(key, record);
    }
    Ok(Inner {
        grants: HashMap::new(),
        floors,
        scopes,
        now_ms: high_water,
        clock_high_water_ms: high_water,
        store: None,
        degraded: false,
        #[cfg(any(test, feature = "test-hooks"))]
        fail_write: None,
        #[cfg(any(test, feature = "test-hooks"))]
        write_attempts: 0,
        #[cfg(any(test, feature = "test-hooks"))]
        fail_write_at: None,
    })
}
pub(super) fn required_string_array(
    object: &Map<String, Value>,
    key: &str,
) -> Result<Vec<String>, ControlError> {
    let values = object
        .get(key)
        .and_then(Value::as_array)
        .ok_or(ControlError::Storage)?;
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or(ControlError::Storage)
        })
        .collect()
}
pub(super) fn parse_correlation(value: &Value) -> Result<OperationCorrelation, ControlError> {
    let object = value.as_object().ok_or(ControlError::Storage)?;
    if !object
        .keys()
        .all(|key| matches!(key.as_str(), "session" | "run"))
    {
        return Err(ControlError::Storage);
    }
    let correlation = OperationCorrelation {
        session: optional_string(object, "session")?,
        run: optional_string(object, "run")?,
    };
    validate_correlation(&correlation).map_err(|_| ControlError::Storage)?;
    Ok(correlation)
}
pub(super) fn valid_installation(installation: &str) -> bool {
    installation.len() == 64 && installation.bytes().all(|byte| byte.is_ascii_hexdigit())
}
pub(super) fn validate_correlation(correlation: &OperationCorrelation) -> Result<(), ControlError> {
    if correlation
        .session
        .as_deref()
        .is_some_and(|id| !valid_id(id))
        || correlation.run.as_deref().is_some_and(|id| !valid_id(id))
    {
        return Err(ControlError::Invalid);
    }
    Ok(())
}
pub(super) fn merge_correlation(
    existing: &mut OperationCorrelation,
    update: &OperationCorrelation,
) -> Result<(), ControlError> {
    if update.session.as_ref().is_some_and(|session| {
        existing
            .session
            .as_ref()
            .is_some_and(|current| current != session)
    }) || update
        .run
        .as_ref()
        .is_some_and(|run| existing.run.as_ref().is_some_and(|current| current != run))
    {
        return Err(ControlError::Conflict);
    }
    if let Some(session) = &update.session {
        existing.session = Some(session.clone());
    }
    if let Some(run) = &update.run {
        existing.run = Some(run.clone());
    }
    Ok(())
}
pub(super) fn hex_encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}
pub(super) fn hex_decode(value: &str, length: usize) -> Result<Vec<u8>, ControlError> {
    if value.len() != length * 2
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(ControlError::Storage);
    }
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(length);
    for pair in bytes.as_chunks::<2>().0 {
        let high = (pair[0] as char)
            .to_digit(16)
            .ok_or(ControlError::Storage)?;
        let low = (pair[1] as char)
            .to_digit(16)
            .ok_or(ControlError::Storage)?;
        decoded.push(((high << 4) | low) as u8);
    }
    Ok(decoded)
}
pub(super) fn push_lp(target: &mut Vec<u8>, bytes: &[u8]) -> Result<(), ControlError> {
    let length = u32::try_from(bytes.len()).map_err(|_| ControlError::Invalid)?;
    target.extend_from_slice(&length.to_be_bytes());
    target.extend_from_slice(bytes);
    if target.len() > MAX_NORMALIZED_BYTES {
        return Err(ControlError::Invalid);
    }
    Ok(())
}
/// Build the exact canonical byte stream specified in contract 07 section 7.
/// `begin_operation` hashes these bytes with SHA-256.
pub fn normalized_request(
    operation: Operation,
    targets: &[&str],
    fields: &[(&str, &str)],
) -> Result<Vec<u8>, ControlError> {
    let (expected_targets, expected_fields): (usize, &[&str]) = match operation {
        Operation::SessionCreate => (0, &["provider", "model"]),
        Operation::RunSubmit => (1, &["input", "profile"]),
        Operation::RunCancel => (2, &[]),
        Operation::QueueAdd => (1, &["input", "profile", "submission_id"]),
        Operation::RunSteer => (2, &["input", "profile", "submission_id"]),
        Operation::SessionRestore => (1, &["provider", "model"]),
        Operation::HistoryRewind => (1, &["target", "revision", "head"]),
        Operation::SessionClose => (1, &[]),
        Operation::SessionList | Operation::SessionInspect | Operation::SessionHistory => {
            return Err(ControlError::Invalid);
        }
        Operation::RunSnapshot
        | Operation::RunObserve
        | Operation::RunLifecycle
        | Operation::ReceiptRead => {
            return Err(ControlError::Invalid);
        }
    };
    if targets.len() != expected_targets
        || fields.len() != expected_fields.len()
        || targets.iter().any(|target| !valid_id(target))
        || fields
            .iter()
            .zip(expected_fields.iter())
            .any(|((name, _), expected)| name != expected)
    {
        return Err(ControlError::Invalid);
    }
    let mut bytes = Vec::new();
    push_lp(&mut bytes, b"NXA-EXT-OPERATION/1")?;
    push_lp(&mut bytes, operation.as_str().as_bytes())?;
    bytes.extend_from_slice(
        &u32::try_from(targets.len())
            .map_err(|_| ControlError::Invalid)?
            .to_be_bytes(),
    );
    for target in targets {
        push_lp(&mut bytes, target.as_bytes())?;
    }
    bytes.extend_from_slice(
        &u32::try_from(fields.len())
            .map_err(|_| ControlError::Invalid)?
            .to_be_bytes(),
    );
    for (name, value) in fields {
        push_lp(&mut bytes, name.as_bytes())?;
        push_lp(&mut bytes, value.as_bytes())?;
    }
    Ok(bytes)
}
/// Digest of one canonical typed request; exported for conformance fixtures.
pub fn operation_digest(
    operation: Operation,
    targets: &[&str],
    fields: &[(&str, &str)],
) -> Result<[u8; 32], ControlError> {
    Ok(sha256(&normalized_request(operation, targets, fields)?))
}
pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_length = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_length.to_be_bytes());
    for block in padded.as_chunks::<64>().0 {
        let mut words = [0u32; 64];
        for (index, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            words[index] = u32::from_be_bytes(*chunk);
        }
        for index in 16..64 {
            let s0 = words[index - 15].rotate_right(7)
                ^ words[index - 15].rotate_right(18)
                ^ (words[index - 15] >> 3);
            let s1 = words[index - 2].rotate_right(17)
                ^ words[index - 2].rotate_right(19)
                ^ (words[index - 2] >> 10);
            words[index] = words[index - 16]
                .wrapping_add(s0)
                .wrapping_add(words[index - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choice = (e & f) ^ (!e & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(choice)
                .wrapping_add(K[index])
                .wrapping_add(words[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(majority);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }
    let mut digest = [0u8; 32];
    for (chunk, word) in digest.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        chunk.copy_from_slice(&word.to_be_bytes());
    }
    digest
}
