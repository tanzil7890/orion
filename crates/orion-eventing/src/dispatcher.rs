use crate::{Delivery, Outbox};
use orion_domain::Scope;
use orion_errors::{Code, Result};

/// Process at most one event. An uncertain commit or acknowledgment must
/// reach the caller without an inline retry.
pub fn dispatch_once(outbox: &impl Outbox, scope: Scope) -> Result<Option<Delivery>> {
    let Some(claim) = outbox.claim(scope)? else {
        return Ok(None);
    };
    if claim.event.scope != scope {
        return Err(Code::Forbidden);
    }
    let delivery = outbox.consume(claim)?;
    outbox.acknowledge(claim)?;
    Ok(Some(delivery))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Claim, Event, Topic};
    use orion_domain::{OperationId, OrganizationId, ProjectId};
    use std::cell::Cell;
    use uuid::Uuid;

    struct Queue {
        scope: Scope,
        next: Result<Option<Claim>>,
        delivery: Result<Delivery>,
        ack: Result<()>,
        calls: Cell<u8>,
    }

    impl Queue {
        fn new() -> Self {
            let scope = Scope {
                org: OrganizationId::generate(),
                project: ProjectId::generate(),
            };
            let event = Event {
                id: Uuid::now_v7(),
                scope,
                operation: OperationId::generate(),
                version: 1,
                topic: Topic::Reconcile,
            };
            Self {
                scope,
                next: Ok(Some(Claim {
                    event,
                    token: Uuid::new_v4(),
                })),
                delivery: Ok(Delivery::Applied),
                ack: Ok(()),
                calls: Cell::new(0),
            }
        }
    }

    impl Outbox for Queue {
        fn claim(&self, scope: Scope) -> Result<Option<Claim>> {
            assert_eq!(self.calls.replace(1), 0);
            assert_eq!(scope, self.scope);
            self.next
        }

        fn consume(&self, claim: Claim) -> Result<Delivery> {
            assert_eq!(self.calls.replace(2), 1);
            assert_eq!(Ok(Some(claim)), self.next);
            self.delivery
        }

        fn acknowledge(&self, claim: Claim) -> Result<()> {
            assert_eq!(self.calls.replace(3), 2);
            assert_eq!(Ok(Some(claim)), self.next);
            self.ack
        }
    }

    #[test]
    fn acknowledge_each_completed_delivery_once() {
        for result in [Delivery::Applied, Delivery::Duplicate, Delivery::Superseded] {
            let mut queue = Queue::new();
            queue.delivery = Ok(result);
            assert_eq!(dispatch_once(&queue, queue.scope), Ok(Some(result)));
            assert_eq!(queue.calls.get(), 3);
        }
    }

    #[test]
    fn empty_or_failed_claim_stops_dispatch() {
        for next in [Ok(None), Err(Code::Unavailable)] {
            let mut queue = Queue::new();
            queue.next = next;
            assert_eq!(dispatch_once(&queue, queue.scope), next.map(|_| None));
            assert_eq!(queue.calls.get(), 1);
        }
    }

    #[test]
    fn foreign_organization_or_project_never_reaches_consumer() {
        for change_org in [true, false] {
            let mut queue = Queue::new();
            if change_org {
                queue.scope.org = OrganizationId::generate();
            } else {
                queue.scope.project = ProjectId::generate();
            }
            assert_eq!(dispatch_once(&queue, queue.scope), Err(Code::Forbidden));
            assert_eq!(queue.calls.get(), 1);
        }
    }

    #[test]
    fn failed_consumer_is_neither_retried_nor_acknowledged() {
        for error in [Code::StaleFence, Code::Unavailable, Code::OutcomeUnknown] {
            let mut queue = Queue::new();
            queue.delivery = Err(error);
            assert_eq!(dispatch_once(&queue, queue.scope), Err(error));
            assert_eq!(queue.calls.get(), 2);
        }
    }

    #[test]
    fn lost_acknowledgment_does_not_repeat_the_effect() {
        let mut queue = Queue::new();
        queue.ack = Err(Code::OutcomeUnknown);
        assert_eq!(
            dispatch_once(&queue, queue.scope),
            Err(Code::OutcomeUnknown)
        );
        assert_eq!(queue.calls.get(), 3);
    }
}
