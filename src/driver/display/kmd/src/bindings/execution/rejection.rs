//! Commit malformed-submission results only after their ordered fence retires.
use super::*;
use crate::submission::Rejection;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    Rejected,
    Canceled,
}

impl Owner {
    pub(super) fn finish_rejection(&self, receipt: Receipt) -> Result<Outcome, NTSTATUS> {
        let node = receipt.node();
        // A public caller may return INVALID_PARAMETER only for Rejected.
        // Cancellation before that commit belongs to the OS preempt/reset;
        // it must return SUCCESS instead of reporting a new malformed device.
        self.wait_state(node, |s| {
            (s.engine.storage.rejection(receipt) != Ok(Rejection::Pending)).then_some(())
        })?;
        let mut service = self.service_exclusive()?;
        service.deliver()?;
        self.with(node, |s| match s.engine.storage.rejection(receipt) {
            Ok(Rejection::Pending) => unreachable!("retirement never becomes pending again"),
            Ok(Rejection::Retired) => {
                s.engine.storage.acknowledge_rejected(receipt);
                Ok(Outcome::Rejected)
            }
            Err(IntakeError::Canceled) => Ok(Outcome::Canceled),
            Err(e) => Err(intake_status(e)),
        })
    }
}
