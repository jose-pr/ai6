//! Limits an Operation sets on its whole subtree: itself and every Operation under it.
//!
//! Both are off unless set. The counts come from the Registry, so every Station agrees: running
//! Missions are the leases the Registry holds, spend is the day's per-Operation counters.

use guatiao::{FromValue, Schema, ToValue};
use guatiao_intake::Form;

use crate::directorates::medical::usage::micro_usd;

/// What an Operation caps across its subtree; an unset cap is not enforced.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SubtreeCaps {
    /// The most Missions that may run at once in the subtree.
    pub max_concurrent: Option<usize>,
    /// Micro-dollars the subtree's Missions may spend in one UTC day.
    pub cost_micro_usd_per_day: Option<u64>,
}

impl SubtreeCaps {
    /// Whether any cap is set.
    pub fn is_limited(&self) -> bool {
        self.max_concurrent.is_some() || self.cost_micro_usd_per_day.is_some()
    }
}

/// The caps as written in configuration (`[operation.ID.subtree]`).
#[derive(Debug, Clone, Default, ToValue, FromValue, Schema, Form)]
#[map(deny_unknown_fields)]
pub struct SubtreeDefinition {
    /// How many Missions may run at once in this Operation and everything under it. Leave it
    /// empty for no limit.
    #[schema(title = "Missions at once, whole subtree")]
    max_concurrent: Option<usize>,
    /// The dollars the Missions of this Operation and everything under it may spend in one UTC
    /// day. Leave it empty for no limit.
    #[schema(title = "Dollars per day, whole subtree")]
    #[form(unit = "USD")]
    cost_usd_per_day: Option<f64>,
}

impl SubtreeDefinition {
    /// Validates the written values.
    ///
    /// # Errors
    ///
    /// Returns a message naming the key when the spend is not a non-negative number.
    pub fn resolve(&self) -> Result<SubtreeCaps, String> {
        let cost_micro_usd_per_day = match self.cost_usd_per_day {
            Some(value) if !value.is_finite() || value < 0.0 => {
                return Err("subtree cost_usd_per_day must not be negative".to_owned());
            }
            Some(value) => Some(micro_usd(value)),
            None => None,
        };
        Ok(SubtreeCaps {
            max_concurrent: self.max_concurrent,
            cost_micro_usd_per_day,
        })
    }
}
