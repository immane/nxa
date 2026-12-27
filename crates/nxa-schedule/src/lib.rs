//! Bounded scheduling transitions. Hosts own clocks, authority and delivery.
#[cfg(unix)]
pub mod command;
pub mod inbox;

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

/// A pending steer can be withdrawn or consumed, never both.
#[derive(Clone, Default)]
pub struct SteeringReceipt(Arc<AtomicU8>);

impl SteeringReceipt {
    pub fn pending(&self) -> bool {
        self.0.load(Ordering::Acquire) == 0
    }

    pub fn consumed(&self) -> bool {
        self.0.load(Ordering::Acquire) == 1
    }

    pub fn withdraw(&self) -> bool {
        self.0
            .compare_exchange(0, 2, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub fn consume(&self) -> bool {
        self.0
            .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}
