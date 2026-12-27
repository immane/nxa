//! Session command lifecycle and single-claim notification transitions.
use crate::inbox::CHILD_RESULT_RETENTION;
use nxa_core::{RunId, provider::ChildCompletion};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

pub const ACTIVE_LIMIT: usize = 2;
pub const RECORD_LIMIT: usize = 16;
pub const RETENTION: Duration = Duration::from_secs(300);

/// An unresolved cleanup still occupies a live slot.
#[derive(Default)]
pub enum Phase<T> {
    #[default]
    Running,
    Stopping,
    CleanupPending,
    Finished(Instant, T),
}

impl<T> Phase<T> {
    pub fn stop(&mut self) {
        if matches!(self, Self::Running) {
            *self = Self::Stopping;
        }
    }

    pub fn finished_at(&self) -> Option<Instant> {
        match self {
            Self::Finished(at, _) => Some(*at),
            _ => None,
        }
    }

    pub fn expired(&self, now: Instant) -> bool {
        self.finished_at()
            .is_some_and(|at| now.saturating_duration_since(at) >= RETENTION)
    }
}

/// Select an eviction only when necessary and only from completed jobs.
pub fn admit(
    records: impl Iterator<Item = Option<Instant>>,
) -> Result<Option<usize>, &'static str> {
    let mut oldest = None;
    let mut active = 0;
    let mut count = 0;
    for (index, at) in records.enumerate() {
        count += 1;
        if let Some(at) = at {
            oldest = Some(oldest.map_or((at, index), |previous| (at, index).min(previous)));
        } else {
            active += 1;
        }
    }
    if active >= ACTIVE_LIMIT {
        return Err(
            "session background command limit reached: up to 2 active commands at once; wait for one to finish",
        );
    }
    Ok(oldest
        .filter(|_| count >= RECORD_LIMIT)
        .map(|(_, index)| index))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    Steer,
    Queue,
}

#[derive(Default)]
struct Claim {
    parent_complete: bool,
    closed: bool,
    ready: Option<(Instant, ChildCompletion)>,
}

/// The task record owns this claim. Explicit inspection remains possible
/// after consumption because the terminal snapshot lives on the task.
pub struct Notice {
    parent: RunId,
    delivery: Delivery,
    claim: Mutex<Claim>,
}

impl Notice {
    pub fn collect(&self) {
        let mut claim = self.claim.lock().unwrap();
        claim.closed = true;
        claim.ready = None;
    }

    /// Only a successful admission consumes an offer. The receiver must not
    /// re-enter this notice while accepting it.
    pub fn offer(
        &self,
        now: Instant,
        accept: impl FnOnce(ChildCompletion, Instant) -> bool,
    ) -> bool {
        let mut claim = self.claim.lock().unwrap();
        if claim.closed || (self.delivery == Delivery::Queue) != claim.parent_complete {
            return false;
        }
        let Some((expires, result)) = &claim.ready else {
            return false;
        };
        if now >= *expires {
            claim.closed = true;
            claim.ready = None;
            return false;
        }
        if !accept(result.clone(), *expires) {
            return false;
        }
        claim.closed = true;
        claim.ready = None;
        true
    }
}

type Wake = Box<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Index {
    notices: Vec<Weak<Notice>>,
    eligible: VecDeque<Arc<Notice>>,
}

impl Index {
    fn matching(&self, parent: &RunId) -> Vec<Arc<Notice>> {
        self.notices
            .iter()
            .filter_map(Weak::upgrade)
            .filter(|notice| &notice.parent == parent)
            .collect()
    }

    fn enqueue(&mut self, notice: Arc<Notice>) -> bool {
        // A delayed host cannot retain unbounded results across record eviction.
        if self.eligible.len() >= RECORD_LIMIT {
            return false;
        }
        self.eligible.push_back(notice);
        self.eligible.len() == 1
    }
}

/// One live session. No host or worker is kept alive by this index.
#[derive(Default)]
pub struct Commands {
    index: Mutex<Index>,
    wake: OnceLock<Wake>,
}

impl Commands {
    pub fn bind(&self, wake: impl Fn() + Send + Sync + 'static) {
        self.wake.get_or_init(|| Box::new(wake));
    }

    /// Take one FIFO batch under the host's inbox lock. A wake is just a
    /// readiness signal; worker scheduling cannot reorder individual offers.
    pub fn take_eligible(&self) -> VecDeque<Arc<Notice>> {
        std::mem::take(&mut self.index.lock().unwrap().eligible)
    }

    pub fn register(&self, parent: RunId, delivery: Delivery) -> Arc<Notice> {
        let notice = Arc::new(Notice {
            parent,
            delivery,
            claim: Mutex::default(),
        });
        let mut index = self.index.lock().unwrap();
        index.notices.retain(|entry| entry.strong_count() != 0);
        index.notices.push(Arc::downgrade(&notice));
        notice
    }

    pub fn complete(&self, notice: &Arc<Notice>, result: ChildCompletion, now: Instant) {
        let mut index = self.index.lock().unwrap();
        let Some(position) = index
            .notices
            .iter()
            .position(|n| n.as_ptr() == Arc::as_ptr(notice))
        else {
            return;
        };
        let mut claim = notice.claim.lock().unwrap();
        if claim.closed || claim.ready.is_some() || result.parent() != &notice.parent {
            return;
        }
        claim.ready = Some((now + CHILD_RESULT_RETENTION, result));
        // If the parent finishes later, its completed notices are already
        // ordered by publication, even when clock readings tie.
        let entry = index.notices.remove(position);
        index.notices.push(entry);
        let wake = claim.parent_complete && index.enqueue(notice.clone());
        drop(claim);
        drop(index);
        if wake && let Some(send) = self.wake.get() {
            send();
        }
    }

    pub fn finish_parent(&self, parent: &RunId, success: bool) {
        let mut index = self.index.lock().unwrap();
        let mut wake = false;
        for notice in index.matching(parent) {
            if !success || notice.delivery == Delivery::Steer {
                notice.collect();
                continue;
            }
            let mut claim = notice.claim.lock().unwrap();
            if claim.closed || claim.parent_complete {
                continue;
            }
            claim.parent_complete = true;
            if claim.ready.is_some() {
                wake |= index.enqueue(notice.clone());
            }
        }
        drop(index);
        if wake && let Some(send) = self.wake.get() {
            send();
        }
    }

    pub fn steer(
        &self,
        parent: &RunId,
        now: Instant,
        mut accept: impl FnMut(ChildCompletion) -> bool,
    ) {
        // Snapshot only published results: a later completion must not jump
        // ahead through an earlier registration position in this boundary.
        let notices = {
            let index = self.index.lock().unwrap();
            let mut notices = index.matching(parent);
            notices.retain(|n| {
                n.delivery == Delivery::Steer && n.claim.lock().unwrap().ready.is_some()
            });
            notices
        };
        for notice in notices {
            notice.offer(now, |result, _| accept(result));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxa_core::{RequestId, provider::ChildStatus};

    fn completion(parent: &RunId) -> ChildCompletion {
        ChildCompletion::new(
            parent.clone(),
            RequestId::new("command-t1").unwrap(),
            ChildStatus::Completed,
            "exit 7".into(),
            false,
        )
        .unwrap()
    }

    #[test]
    fn steering_is_parent_only_and_a_rejected_boundary_does_not_consume() {
        let commands = Commands::default();
        let run = RunId::new("parent").unwrap();
        let notice = commands.register(run.clone(), Delivery::Steer);
        let now = Instant::now();
        commands.complete(&notice, completion(&run), now);
        commands.steer(&RunId::new("other").unwrap(), now, |_| {
            panic!("stale steer")
        });
        commands.steer(&run, now, |_| false);
        let mut count = 0;
        for _ in 0..2 {
            commands.steer(&run, now, |_| {
                count += 1;
                true
            });
        }
        assert_eq!(count, 1);
        let late = commands.register(run.clone(), Delivery::Steer);
        commands.finish_parent(&run, true);
        commands.complete(&late, completion(&run), now);
        commands.steer(&run, now, |_| panic!("late steer"));
    }

    #[test]
    fn queue_requires_success_in_either_order_and_explicit_wait_can_win() {
        let now = Instant::now();
        for parent_first in [false, true] {
            for success in [false, true] {
                let commands = Commands::default();
                let wakes = Arc::new(Mutex::new(Vec::new()));
                let received = wakes.clone();
                commands.bind(move || received.lock().unwrap().push(()));
                let parent = RunId::new("parent").unwrap();
                let notice = commands.register(parent.clone(), Delivery::Queue);
                if parent_first {
                    commands.finish_parent(&parent, success);
                    commands.complete(&notice, completion(&parent), now);
                } else {
                    commands.complete(&notice, completion(&parent), now);
                    assert!(!notice.offer(now, |_, _| true));
                    commands.finish_parent(&parent, success);
                }
                assert_eq!(wakes.lock().unwrap().len(), usize::from(success));
                assert!(!notice.offer(now, |_, _| false));
                notice.collect();
                assert!(!notice.offer(now, |_, _| true));
            }
        }
    }

    #[test]
    fn delayed_host_receives_one_fifo_batch_across_parent_completion() {
        let commands = Commands::default();
        let (send, wakes) = std::sync::mpsc::channel();
        commands.bind(move || send.send(()).unwrap());
        let parent = RunId::new("parent").unwrap();
        let register = || commands.register(parent.clone(), Delivery::Queue);
        let [a, b, c, d] = [register(), register(), register(), register()];
        let now = Instant::now();
        let publish = |notice| commands.complete(notice, completion(&parent), now);
        publish(&b);
        publish(&a);
        commands.finish_parent(&parent, true);
        publish(&c);
        a.collect();
        assert_eq!(wakes.try_iter().count(), 1);
        let mut batch = commands.take_eligible();
        publish(&d);
        assert_eq!(wakes.try_iter().count(), 1);
        batch.retain(|notice| notice.offer(now, |_, _| true));
        assert_eq!(batch.len(), 2);
        assert!(Arc::ptr_eq(&batch[0], &b));
        assert!(Arc::ptr_eq(&batch[1], &c));
        assert!(Arc::ptr_eq(&commands.take_eligible()[0], &d));
    }

    #[test]
    fn queue_expiry_and_acceptance_are_final() {
        let now = Instant::now();
        for expired in [false, true] {
            let commands = Commands::default();
            let parent = RunId::new("p").unwrap();
            let notice = commands.register(parent.clone(), Delivery::Queue);
            commands.finish_parent(&parent, true);
            commands.complete(&notice, completion(&parent), now);
            let time = if expired {
                now + CHILD_RESULT_RETENTION
            } else {
                now
            };
            assert_eq!(notice.offer(time, |_, _| true), !expired);
            assert!(!notice.offer(time, |_, _| true));
        }
    }

    #[test]
    fn unresolved_cleanup_is_not_evictable() {
        let now = Instant::now();
        let mut phase = Phase::<()>::Running;
        phase.stop();
        phase.stop();
        assert!(matches!(phase, Phase::Stopping));
        phase = Phase::CleanupPending;
        let error = admit([None, phase.finished_at()].into_iter()).unwrap_err();
        assert!(
            error.contains(&format!("up to {ACTIVE_LIMIT} active commands")),
            "{error}"
        );
        let mut records = [Some(now); RECORD_LIMIT];
        records[0] = phase.finished_at();
        assert_eq!(admit(records.into_iter()), Ok(Some(1)));
        assert!(!phase.expired(now + RETENTION));
        phase = Phase::Finished(now, ());
        phase.stop();
        assert!(phase.expired(now + RETENTION));
    }
}
