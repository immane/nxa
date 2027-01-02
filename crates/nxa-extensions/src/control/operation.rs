use super::*;

impl ExtensionControl {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner {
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
            }),
        }
    }
    /// Open a host-selected private ledger directory. This is the only
    /// durable-mode constructor and has no CLI or HTTP activation path.
    pub fn open(directory: impl Into<PathBuf>) -> Result<Self, ControlError> {
        let (inner, store) = open_ledger(&directory.into())?;
        Ok(Self {
            inner: Mutex::new(Inner {
                store: Some(store),
                ..inner
            }),
        })
    }
    /// Test-only durable failure injection used by server integration tests.
    #[cfg(any(test, feature = "test-hooks"))]
    #[doc(hidden)]
    pub fn fail_write_after_commits(&self, additional: usize, stage: u8) {
        let mut inner = self.inner.lock().expect("control lockable");
        let failure = match stage {
            0 => WriteFailure::Temp,
            1 => WriteFailure::FileSync,
            2 => WriteFailure::Rename,
            _ => WriteFailure::DirSync,
        };
        inner.fail_write_at = Some((inner.write_attempts.saturating_add(additional), failure));
    }
    /// Logical time used by the installed server adapter. Memory mode permits
    /// the explicit host-controlled clock; durable mode commits a monotonic
    /// high-water mark and rejects backward moves.
    pub fn set_now(&self, now_ms: u64) -> Result<(), ControlError> {
        let mut inner = self.inner.lock().expect("control lockable");
        if inner.store.is_none() {
            inner.now_ms = now_ms;
            inner.clock_high_water_ms = inner.clock_high_water_ms.max(now_ms);
            return Ok(());
        }
        inner.ensure_available()?;
        let current = inner.now_ms.max(inner.clock_high_water_ms);
        if now_ms < current {
            return Err(ControlError::Conflict);
        }
        let old_now = inner.now_ms;
        let old_high = inner.clock_high_water_ms;
        inner.now_ms = now_ms;
        inner.clock_high_water_ms = now_ms;
        if let Err(error) = inner.commit() {
            inner.now_ms = old_now;
            inner.clock_high_water_ms = old_high;
            return Err(error);
        }
        Ok(())
    }
    #[must_use]
    pub fn now_ms(&self) -> u64 {
        self.inner.lock().expect("control lockable").now_ms
    }
}
