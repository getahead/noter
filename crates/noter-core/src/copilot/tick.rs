//! One tick at a time per call (`cpt-noter-state-core-copilot-tick`): the scheduler's internal
//! states, never a protocol variant. A parallel fan-out is one tick.

/// Why a tick runs.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Cause {
    /// A signal in a confirmed line, or a high-confidence question hypothesis (`speculative`).
    Signal {
        speculative: Option<String>,
    },
    TopicShift,
    Periodic,
    CatchUp,
    Ask {
        question: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Trigger {
    pub cause: Cause,
    /// When the trigger arrived (ms since the epoch); kept through coalescing for deadlines.
    pub at_ms: i64,
}

impl Trigger {
    pub(crate) fn solicited(&self) -> bool {
        matches!(self.cause, Cause::CatchUp | Cause::Ask { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Idle,
    Running,
    Pending,
    Blocked,
    Stopped,
}

#[derive(Debug)]
pub(crate) struct Scheduler {
    phase: Phase,
    /// Work that arrived while a tick ran (or while blocked), in arrival order.
    pending: Vec<Trigger>,
    /// A tick is in flight; it may be running while the guards block new ones.
    running: bool,
}

impl Scheduler {
    pub(crate) fn new(blocked: bool) -> Self {
        Self {
            phase: if blocked { Phase::Blocked } else { Phase::Idle },
            pending: Vec::new(),
            running: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn phase(&self) -> Phase {
        self.phase
    }

    /// A new trigger: `Some(batch)` when it claims the slot (the caller runs that tick), or
    /// `None` when it was coalesced, blocked or the task stopped.
    // @cpt-state:cpt-noter-state-core-copilot-tick:p1
    pub(crate) fn trigger(&mut self, t: Trigger) -> Option<Vec<Trigger>> {
        match self.phase {
            Phase::Stopped | Phase::Blocked => None,
            // @cpt-begin:cpt-noter-state-core-copilot-tick:p1:inst-st-tick-start
            Phase::Idle => {
                self.phase = Phase::Running;
                self.running = true;
                Some(vec![t])
            }
            // @cpt-end:cpt-noter-state-core-copilot-tick:p1:inst-st-tick-start
            // @cpt-begin:cpt-noter-state-core-copilot-tick:p1:inst-st-tick-pending
            // @cpt-begin:cpt-noter-state-core-copilot-tick:p1:inst-st-tick-coalesce
            Phase::Running | Phase::Pending => {
                self.phase = Phase::Pending;
                self.pending.push(t);
                None
            } // @cpt-end:cpt-noter-state-core-copilot-tick:p1:inst-st-tick-coalesce
              // @cpt-end:cpt-noter-state-core-copilot-tick:p1:inst-st-tick-pending
        }
    }

    /// The running tick ended (success, failure or cancellation): the coalesced work, when any,
    /// claims the slot again.
    pub(crate) fn finish(&mut self) -> Option<Vec<Trigger>> {
        self.running = false;
        match self.phase {
            // @cpt-begin:cpt-noter-state-core-copilot-tick:p1:inst-st-tick-next
            Phase::Pending => {
                self.phase = Phase::Running;
                self.running = true;
                Some(std::mem::take(&mut self.pending))
            }
            // @cpt-end:cpt-noter-state-core-copilot-tick:p1:inst-st-tick-next
            // @cpt-begin:cpt-noter-state-core-copilot-tick:p1:inst-st-tick-idle
            Phase::Running => {
                self.phase = Phase::Idle;
                None
            }
            // @cpt-end:cpt-noter-state-core-copilot-tick:p1:inst-st-tick-idle
            Phase::Idle | Phase::Blocked | Phase::Stopped => None,
        }
    }

    /// The guards changed. Blocking drops the pending work (its output would be ineligible);
    /// clearing every guard returns to idle, or to the tick still in flight.
    pub(crate) fn set_blocked(&mut self, blocked: bool) {
        match (self.phase, blocked) {
            (Phase::Stopped, _) => {}
            // @cpt-begin:cpt-noter-state-core-copilot-tick:p1:inst-st-tick-blocked
            (Phase::Idle | Phase::Running | Phase::Pending, true) => {
                self.phase = Phase::Blocked;
                self.pending.clear();
            }
            // @cpt-end:cpt-noter-state-core-copilot-tick:p1:inst-st-tick-blocked
            // @cpt-begin:cpt-noter-state-core-copilot-tick:p1:inst-st-tick-resume
            (Phase::Blocked, false) => {
                self.phase = if self.running {
                    Phase::Running
                } else {
                    Phase::Idle
                };
            }
            // @cpt-end:cpt-noter-state-core-copilot-tick:p1:inst-st-tick-resume
            _ => {}
        }
    }

    /// Capture stopped or discarded, or the core shuts down: no trigger is accepted again.
    pub(crate) fn stop(&mut self) {
        // @cpt-begin:cpt-noter-state-core-copilot-tick:p1:inst-st-tick-stop
        self.phase = Phase::Stopped;
        self.pending.clear();
        // @cpt-end:cpt-noter-state-core-copilot-tick:p1:inst-st-tick-stop
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: i64) -> Trigger {
        Trigger {
            cause: Cause::Signal { speculative: None },
            at_ms: ms,
        }
    }

    fn ask(q: &str, ms: i64) -> Trigger {
        Trigger {
            cause: Cause::Ask { question: q.into() },
            at_ms: ms,
        }
    }

    #[test]
    fn one_tick_runs_and_later_triggers_coalesce_with_their_times() {
        let mut s = Scheduler::new(false);
        assert_eq!(s.trigger(at(1)), Some(vec![at(1)]));
        assert_eq!(s.phase(), Phase::Running);
        assert_eq!(s.trigger(at(2)), None);
        assert_eq!(s.trigger(ask("who?", 3)), None);
        assert_eq!(s.phase(), Phase::Pending);
        let next = s.finish().unwrap();
        assert_eq!(next, vec![at(2), ask("who?", 3)]);
        assert!(next[1].solicited() && !next[0].solicited());
        assert_eq!(s.phase(), Phase::Running);
        assert_eq!(s.finish(), None);
        assert_eq!(s.phase(), Phase::Idle);
    }

    #[test]
    fn blocking_drops_pending_work_and_resuming_keeps_the_tick_in_flight() {
        let mut s = Scheduler::new(false);
        s.trigger(at(1));
        s.trigger(at(2));
        s.set_blocked(true);
        assert_eq!(s.phase(), Phase::Blocked);
        assert_eq!(s.trigger(at(3)), None);
        s.set_blocked(false);
        assert_eq!(s.phase(), Phase::Running);
        assert_eq!(s.finish(), None);
        assert_eq!(s.phase(), Phase::Idle);
        // Blocked from the start: no tick until the guards clear.
        let mut b = Scheduler::new(true);
        assert_eq!(b.trigger(at(1)), None);
        b.set_blocked(false);
        assert_eq!(b.phase(), Phase::Idle);
        assert!(b.trigger(at(2)).is_some());
        // A tick that ends while blocked leaves it blocked.
        b.set_blocked(true);
        assert_eq!(b.finish(), None);
        b.set_blocked(false);
        assert_eq!(b.phase(), Phase::Idle);
    }

    #[test]
    fn a_stopped_task_takes_no_more_triggers() {
        let mut s = Scheduler::new(false);
        s.trigger(at(1));
        s.trigger(at(2));
        s.stop();
        assert_eq!(s.finish(), None);
        assert_eq!(s.trigger(at(3)), None);
        s.set_blocked(false);
        assert_eq!(s.phase(), Phase::Stopped);
    }
}
