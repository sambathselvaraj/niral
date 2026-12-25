use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// Lets a caller stop a render from another thread, or bound how long it takes.
#[derive(Debug, Default)]
pub struct Control {
    cancelled: AtomicBool,
    deadline: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Stop {
    #[error("the render was cancelled")]
    Cancelled,
    #[error("the render took too long")]
    TimedOut,
    #[error("a script ran for too many steps")]
    TooManySteps,
}

impl Control {
    pub fn with_deadline(deadline: Instant) -> Self {
        Control { cancelled: AtomicBool::new(false), deadline: Some(deadline) }
    }

    pub fn cancel(&self) {
        // Nothing else is published through the flag, so no ordering is needed.
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn check(&self) -> Result<(), Stop> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(Stop::Cancelled);
        }
        match self.deadline {
            Some(deadline) if Instant::now() >= deadline => Err(Stop::TimedOut),
            _ => Ok(()),
        }
    }
}
