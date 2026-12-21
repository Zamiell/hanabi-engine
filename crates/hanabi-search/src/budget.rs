//! Request-scoped deadline checks inside recursive convention compilation.
//!
//! The private unwind signal crosses the existing infallible inference APIs.
//! Catch it only at transaction boundaries: incomplete candidates are discarded,
//! RAII restores inference scopes, and ordinary panics are always propagated.
use crate::{AnalysisControl, AnalysisStopped};
use std::{
    cell::RefCell,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    time::{Duration, Instant},
};

/// Live per-move ceiling. Every requested move-time limit is capped here.
#[cfg(all(not(test), not(target_family = "wasm")))]
pub(crate) const MAX_MOVE_TIME: Duration = Duration::from_secs(120);
/// The browser build cannot stop at a deadline: WebAssembly panics abort, so
/// the unwind that returns a best-so-far result would kill the engine. There
/// an analysis runs to completion, and the page stops a run by ending its
/// worker. The ceiling only guards against a runaway search.
#[cfg(all(not(test), target_family = "wasm"))]
pub(crate) const MAX_MOVE_TIME: Duration = Duration::from_mins(30);
/// Unit tests check analysis results, not speed. A wall-clock ceiling made
/// their outcome depend on machine load (a best-so-far fallback replaced the
/// completed decision), so unit tests use a much higher ceiling and treat
/// reaching it as a failure; see [`assert_explicit_test_limit`]. Live speed is
/// measured separately, outside pass/fail correctness tests.
#[cfg(test)]
pub(crate) const MAX_MOVE_TIME: Duration = Duration::from_mins(30);

/// Reject a deadline fallback in unit tests unless the test asked for a short
/// limit on purpose (to exercise the fallback itself).
#[cfg(test)]
pub(crate) fn assert_explicit_test_limit(limit: Duration) {
    assert!(
        limit < MAX_MOVE_TIME,
        "analysis ran out of time: it reached the {}s unit-test move ceiling, so the \
         planner would return an unfinished best-so-far move instead of a completed \
         decision. This is an engine speed problem, not a convention disagreement.",
        MAX_MOVE_TIME.as_secs()
    );
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Stop {
    MoveDeadline,
    Request(AnalysisStopped),
}
struct Signal(Stop);
struct Active {
    deadline: Instant,
    request: crate::control::RequestInterrupt,
}
thread_local! {
    static ACTIVE: RefCell<Vec<Active>> = const { RefCell::new(Vec::new()) };
}

pub(crate) struct Scope;
impl Scope {
    pub(crate) fn enter(limit: Duration, control: &AnalysisControl) -> Self {
        ACTIVE.with_borrow_mut(|active| {
            active.push(Active {
                deadline: Instant::now() + limit.min(MAX_MOVE_TIME),
                request: control.interrupt_handle(),
            });
        });
        Self
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.with_borrow_mut(|active| {
            active.pop();
        });
    }
}

pub(crate) fn checkpoint() {
    let stopped = ACTIVE.with_borrow(|active| {
        if active.is_empty() {
            return None;
        }
        let now = Instant::now();
        // Explicit cancellation/deadlines take precedence over a best-so-far result.
        for scope in active {
            if let Some(reason) = scope.request.reason_at(|| now) {
                return Some(Stop::Request(reason));
            }
        }
        active
            .iter()
            .any(|scope| now >= scope.deadline)
            .then_some(Stop::MoveDeadline)
    });
    if let Some(reason) = stopped {
        // Unlike panic!, this does not invoke the application's panic hook.
        resume_unwind(Box::new(Signal(reason)));
    }
}

pub(crate) fn run<T>(operation: impl FnOnce() -> T) -> Result<T, Stop> {
    match catch_unwind(AssertUnwindSafe(operation)) {
        Ok(value) => Ok(value),
        Err(payload) => match payload.downcast::<Signal>() {
            Ok(signal) => Err(signal.0),
            Err(payload) => resume_unwind(payload),
        },
    }
}

impl Stop {
    pub(crate) const fn reason(self) -> AnalysisStopped {
        match self {
            Self::MoveDeadline => AnalysisStopped::Deadline,
            Self::Request(reason) => reason,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deadline_unwinds_scopes_and_does_not_swallow_other_panics() {
        let control = AnalysisControl::default();
        let stopped = run(|| {
            let _scope = Scope::enter(Duration::ZERO, &control);
            checkpoint();
        });
        assert_eq!(stopped, Err(Stop::MoveDeadline));
        checkpoint(); // The expired scope was removed on unwind.
        let ordinary = catch_unwind(|| run(|| std::panic::resume_unwind(Box::new(42_u8))));
        assert_eq!(*ordinary.unwrap_err().downcast::<u8>().unwrap(), 42);
    }

    #[test]
    fn unit_tests_reject_fallbacks_at_the_default_ceiling_only() {
        assert_explicit_test_limit(Duration::from_millis(100));
        let reached = catch_unwind(|| assert_explicit_test_limit(MAX_MOVE_TIME));
        let message = *reached.unwrap_err().downcast::<String>().unwrap();
        assert!(message.starts_with("analysis ran out of time"), "{message}");
        assert_eq!(
            crate::PlannerConfig::default().move_time_limit,
            MAX_MOVE_TIME
        );
    }

    #[test]
    fn nested_scopes_cannot_extend_budget_and_requests_take_precedence() {
        let control = AnalysisControl::default();
        let _outer = Scope::enter(Duration::ZERO, &control);
        let _inner = Scope::enter(Duration::from_secs(600), &control);
        ACTIVE.with_borrow(|active| {
            assert!(active.last().unwrap().deadline <= Instant::now() + MAX_MOVE_TIME);
        });
        assert_eq!(run(checkpoint), Err(Stop::MoveDeadline));
        let token = crate::CancellationToken::default();
        let cancelled = AnalysisControl::new(token.clone(), None, u64::MAX);
        let _request = Scope::enter(MAX_MOVE_TIME, &cancelled);
        token.cancel();
        assert_eq!(
            run(checkpoint),
            Err(Stop::Request(AnalysisStopped::Cancelled))
        );
    }
}
