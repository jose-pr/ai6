//! Caps that count a whole subtree of Operations, read inside the lease claim.
//!
//! A Mission is placed by whichever Station leases its brief, so the number of running Missions
//! under an Operation is the number of leases the Registry holds for the Operation and everything
//! under it. [`BriefStore::claim_with_lease_within`](super::store::BriefStore::claim_with_lease_within)
//! counts them in the transaction that takes the brief, so two Stations cannot both take the last
//! place.

use std::collections::BTreeSet;

use super::store::Lease;

/// One Operation's cap on the Missions running in its subtree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtreeCap {
    /// The Operation that sets the cap.
    pub ancestor: String,
    /// The Operation and every Operation under it.
    pub operations: BTreeSet<String>,
    /// The most Missions that may run in `operations` at once.
    pub limit: usize,
}

/// A cap that had no room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapRefusal {
    /// The Operation that sets the cap.
    pub ancestor: String,
    /// Its limit.
    pub limit: usize,
    /// The Missions running in its subtree.
    pub running: usize,
}

impl std::fmt::Display for CapRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Operation {:?} is at its subtree max_concurrent: {} of {} Missions are running under it",
            self.ancestor, self.running, self.limit
        )
    }
}

/// The caps a claim must hold, nearest Operation first, and the Missions that take no place.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubtreeGuard {
    /// The caps of the claimed Mission's Operation and of each ancestor.
    pub caps: Vec<SubtreeCap>,
    /// Missions waiting for a person: a lease on one has no harness running and counts for nothing.
    pub waiting: BTreeSet<String>,
}

impl SubtreeGuard {
    /// Whether the guard holds no cap.
    pub fn is_empty(&self) -> bool {
        self.caps.is_empty()
    }

    /// The first cap, nearest first, that has no room for one more Mission among `leases`.
    pub fn refusal(&self, leases: &[Lease]) -> Option<CapRefusal> {
        self.caps.iter().find_map(|cap| {
            let running = leases
                .iter()
                .filter(|lease| {
                    let meta = lease.meta();
                    meta.operation
                        .as_deref()
                        .is_some_and(|operation| cap.operations.contains(operation))
                        && !meta
                            .mission_id
                            .as_deref()
                            .is_some_and(|mission| self.waiting.contains(mission))
                })
                .count();
            (running >= cap.limit).then(|| CapRefusal {
                ancestor: cap.ancestor.clone(),
                limit: cap.limit,
                running,
            })
        })
    }
}

/// What a claim under a [`SubtreeGuard`] came to.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum LeaseClaim {
    /// The brief was claimed.
    Leased(Lease),
    /// No queued brief matched.
    Empty,
    /// A cap had no room; the brief stays queued.
    Capped(CapRefusal),
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::{Arc, Barrier};

    use super::*;
    use crate::LeaseMeta;
    use crate::directorates::registry::store::DEFAULT_LEASE;
    use crate::directorates::registry::suite::{Store, backend_tests, brief};

    backend_tests!(
        a_cap_refuses_the_claim_that_would_exceed_it_naming_its_operation,
        two_stations_claiming_at_once_cannot_both_take_the_last_place,
        a_waiting_mission_takes_no_place_and_no_cap_changes_nothing,
    );

    fn cap(ancestor: &str, under: &[&str], limit: usize) -> SubtreeCap {
        SubtreeCap {
            ancestor: ancestor.to_owned(),
            operations: under
                .iter()
                .map(|operation| (*operation).to_owned())
                .collect(),
            limit,
        }
    }

    fn meta(operation: &str, mission: &str) -> LeaseMeta {
        LeaseMeta {
            operation: Some(operation.to_owned()),
            mission_id: Some(mission.to_owned()),
            ..LeaseMeta::default()
        }
    }

    fn guard(caps: Vec<SubtreeCap>) -> SubtreeGuard {
        SubtreeGuard {
            caps,
            waiting: BTreeSet::new(),
        }
    }

    fn leased(claim: LeaseClaim) -> Lease {
        match claim {
            LeaseClaim::Leased(lease) => lease,
            other => panic!("expected a lease, got {other:?}"),
        }
    }

    /// A parent `P` with children `A` and `B` and a grandchild `A1`: a cap of 2 on `P` refuses the
    /// third running Mission whichever child it is for, and names `P`.
    fn a_cap_refuses_the_claim_that_would_exceed_it_naming_its_operation(store: &dyn Store) {
        let registry = store.handle();
        for id in ["one", "two", "three", "four"] {
            registry.submit_brief(&brief(id)).unwrap();
        }
        let tree = ["P", "A", "B", "A1"];
        let own = |operation: &str| cap(operation, &[operation], 1);
        let under_p = guard(vec![own("A1"), cap("P", &tree, 2)]);

        leased(
            registry
                .claim_with_lease_within(
                    Some("manual--one"),
                    "s",
                    DEFAULT_LEASE,
                    meta("A1", "one"),
                    &under_p,
                )
                .unwrap(),
        );
        let under_p_for_b = guard(vec![cap("P", &tree, 2)]);
        leased(
            registry
                .claim_with_lease_within(
                    Some("manual--two"),
                    "s",
                    DEFAULT_LEASE,
                    meta("B", "two"),
                    &under_p_for_b,
                )
                .unwrap(),
        );
        let LeaseClaim::Capped(refusal) = registry
            .claim_with_lease_within(
                Some("manual--three"),
                "s",
                DEFAULT_LEASE,
                meta("A", "three"),
                &under_p_for_b,
            )
            .unwrap()
        else {
            panic!("the third Mission under P is refused");
        };
        assert_eq!(
            refusal,
            CapRefusal {
                ancestor: "P".to_owned(),
                limit: 2,
                running: 2,
            }
        );
        assert!(refusal.to_string().contains("\"P\""), "{refusal}");
        // The refused brief stays queued, unclaimed.
        assert!(
            registry
                .list_new()
                .unwrap()
                .iter()
                .any(|queued| queued.key() == "manual--three")
        );
        assert_eq!(registry.leases().unwrap().len(), 2);

        // An Operation outside the subtree is not counted.
        leased(
            registry
                .claim_with_lease_within(
                    Some("manual--four"),
                    "s",
                    DEFAULT_LEASE,
                    meta("Elsewhere", "four"),
                    &guard(vec![cap("Elsewhere", &["Elsewhere"], 1)]),
                )
                .unwrap(),
        );
    }

    /// Two Stations claim two briefs of different children at the same moment against a cap of 1:
    /// exactly one holds a lease afterwards, whichever way the threads interleave.
    fn two_stations_claiming_at_once_cannot_both_take_the_last_place(store: &dyn Store) {
        for round in 0..8 {
            let registry = store.handle();
            let (left, right) = (format!("left-{round}"), format!("right-{round}"));
            registry.submit_brief(&brief(&left)).unwrap();
            registry.submit_brief(&brief(&right)).unwrap();
            let before = registry.leases().unwrap().len();
            let barrier = Arc::new(Barrier::new(2));
            let claims: Vec<_> = [("A", &left), ("B", &right)]
                .into_iter()
                .map(|(operation, id)| {
                    let handle = store.handle();
                    let barrier = Arc::clone(&barrier);
                    let (operation, id) = (operation.to_owned(), id.clone());
                    std::thread::spawn(move || {
                        let guard = guard(vec![cap("P", &["P", "A", "B"], before + 1)]);
                        barrier.wait();
                        handle.claim_with_lease_within(
                            Some(&format!("manual--{id}")),
                            &format!("station-{operation}"),
                            DEFAULT_LEASE,
                            meta(&operation, &id),
                            &guard,
                        )
                    })
                })
                .collect();
            let outcomes: Vec<_> = claims
                .into_iter()
                .map(|claim| claim.join().unwrap().unwrap())
                .collect();
            let leased_now = outcomes
                .iter()
                .filter(|outcome| matches!(outcome, LeaseClaim::Leased(_)))
                .count();
            let capped = outcomes
                .iter()
                .filter(|outcome| matches!(outcome, LeaseClaim::Capped(_)))
                .count();
            assert_eq!((leased_now, capped), (1, 1), "round {round}: {outcomes:?}");
            assert_eq!(registry.leases().unwrap().len(), before + 1);
        }
    }

    fn a_waiting_mission_takes_no_place_and_no_cap_changes_nothing(store: &dyn Store) {
        let registry = store.handle();
        for id in ["one", "two", "three"] {
            registry.submit_brief(&brief(id)).unwrap();
        }
        // With no cap the claim is the plain one.
        leased(
            registry
                .claim_with_lease_within(
                    Some("manual--one"),
                    "s",
                    DEFAULT_LEASE,
                    meta("A", "one"),
                    &SubtreeGuard::default(),
                )
                .unwrap(),
        );
        let mut capped = guard(vec![cap("P", &["P", "A"], 1)]);
        assert!(matches!(
            registry
                .claim_with_lease_within(
                    Some("manual--two"),
                    "s",
                    DEFAULT_LEASE,
                    meta("A", "two"),
                    &capped,
                )
                .unwrap(),
            LeaseClaim::Capped(_)
        ));
        // Mission "one" now waits for a person: it holds no place.
        capped.waiting.insert("one".to_owned());
        leased(
            registry
                .claim_with_lease_within(
                    Some("manual--two"),
                    "s",
                    DEFAULT_LEASE,
                    meta("A", "two"),
                    &capped,
                )
                .unwrap(),
        );
        // Nothing queued under that key: the claim is empty, not capped.
        assert_eq!(
            registry
                .claim_with_lease_within(
                    Some("manual--absent"),
                    "s",
                    DEFAULT_LEASE,
                    meta("A", "absent"),
                    &capped,
                )
                .unwrap(),
            LeaseClaim::Empty
        );
        // The plain claim of the trait still works as before.
        assert!(
            registry
                .claim_with_lease(
                    Some("manual--three"),
                    "s",
                    DEFAULT_LEASE,
                    LeaseMeta::default()
                )
                .unwrap()
                .is_some()
        );
    }
}
