//! Keys a parent Operation locks: the value it holds is a ceiling for every Operation under it.
//!
//! A child may set a locked key tighter, never looser. Only keys with an order of strictness can
//! be locked ([`LOCKABLE`]). The check reads the resolved Operations, so a value a child inherits
//! and one it sets count alike, and `inherit = false` is no way out: the key it then leaves unset
//! is the loosest value there is.

use std::collections::BTreeMap;

use crate::directorates::m::roster::{Operation, RosterError, clearance_rank};
use crate::directorates::medical::usage::usd_text;

/// The keys an Operation may list in `locked`, with what "tighter" means for each: a lower number
/// (unset is no limit, the loosest), a lower clearance, or `private` on.
pub const LOCKABLE: [&str; 7] = [
    "clearance",
    "max_concurrent",
    "private",
    "budget.run_tokens",
    "budget.mission_tokens",
    "budget.mission_cost_usd",
    "budget.operation_cost_usd_per_day",
];

/// Refuses a `locked` list that names a key with no order of strictness.
///
/// # Errors
///
/// Returns a message naming the first key that cannot be locked.
pub fn validate(locked: &[String]) -> Result<(), String> {
    match locked.iter().find(|key| !LOCKABLE.contains(&key.as_str())) {
        Some(key) => Err(format!(
            "locked: {key:?} cannot be locked; the lockable keys are {}",
            LOCKABLE.join(", ")
        )),
        None => Ok(()),
    }
}

/// How one Operation holds a lockable key, comparable with an ancestor's.
#[derive(Debug, Clone, PartialEq)]
enum Held {
    /// A number where lower is tighter; `None` is no limit.
    Limit(Option<u64>, Unit),
    /// A clearance level, by rank, and its name.
    Level(usize, String),
    /// Whether the key is on, where on is tighter.
    On(bool),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Unit {
    Count,
    Usd,
}

impl Held {
    fn of(operation: &Operation, key: &str) -> Option<Self> {
        let budget = &operation.budget;
        Some(match key {
            "clearance" => Self::Level(
                clearance_rank(&operation.clearance).ok()?,
                operation.clearance.clone(),
            ),
            "max_concurrent" => Self::Limit(
                operation.max_concurrent.map(|limit| limit as u64),
                Unit::Count,
            ),
            "private" => Self::On(operation.private),
            "budget.run_tokens" => Self::Limit(budget.run_tokens, Unit::Count),
            "budget.mission_tokens" => Self::Limit(budget.mission_tokens, Unit::Count),
            "budget.mission_cost_usd" => Self::Limit(budget.mission_cost_micro_usd, Unit::Usd),
            "budget.operation_cost_usd_per_day" => {
                Self::Limit(budget.operation_cost_micro_usd_per_day, Unit::Usd)
            }
            _ => return None,
        })
    }

    /// Whether `self` is looser than the `ceiling` an ancestor holds.
    fn exceeds(&self, ceiling: &Self) -> bool {
        match (self, ceiling) {
            (Self::Limit(own, _), Self::Limit(Some(ceiling), _)) => {
                own.is_none_or(|own| own > *ceiling)
            }
            (Self::Level(own, _), Self::Level(ceiling, _)) => own > ceiling,
            (Self::On(own), Self::On(ceiling)) => *ceiling && !own,
            _ => false,
        }
    }

    fn show(&self) -> String {
        match self {
            Self::Limit(None, _) => "no limit".to_owned(),
            Self::Limit(Some(value), Unit::Count) => value.to_string(),
            Self::Limit(Some(value), Unit::Usd) => format!("${}", usd_text(*value)),
            Self::Level(_, name) => name.clone(),
            Self::On(on) => on.to_string(),
        }
    }
}

/// Refuses the first Operation that holds a key looser than an ancestor locks it, naming the
/// key and both Operations.
///
/// # Errors
///
/// Returns the refusal as a roster error.
pub(crate) fn check<'a>(
    operations: impl IntoIterator<Item = &'a Operation>,
) -> Result<(), RosterError> {
    let operations: BTreeMap<&str, &Operation> = operations
        .into_iter()
        .map(|operation| (operation.id.as_str(), operation))
        .collect();
    for (&id, &operation) in &operations {
        let mut ancestor = operation.parent.as_deref();
        // The tree was checked before; the bound only guards the loop.
        for _ in 0..operations.len() {
            let Some(parent) = ancestor.and_then(|parent| operations.get(parent)) else {
                break;
            };
            for key in &parent.locked {
                let (Some(own), Some(ceiling)) = (Held::of(operation, key), Held::of(parent, key))
                else {
                    continue;
                };
                if own.exceeds(&ceiling) {
                    return Err(crate::directorates::m::roster::error(format!(
                        "Operation {id:?}: {key} is {} but its ancestor {:?} locks it at {} \
                         (a child may set it tighter, never looser)",
                        own.show(),
                        parent.id,
                        ceiling.show()
                    )));
                }
            }
            ancestor = parent.parent.as_deref();
        }
    }
    Ok(())
}
