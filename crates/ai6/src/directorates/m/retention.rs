//! Retention: how long an Operation keeps its settled Missions before the Station purges them.
//!
//! `[operation.ID.retention]` is off until `settled_missions` is set, so nothing is purged
//! unless asked. A Mission counts as settled for that long from the end of its last Run, or from
//! its brief's creation when it never had one; a brief that carries neither is never purged. A
//! pass removes at most `max_per_pass` Missions, oldest first, so a first pass over a long
//! history does not hold the Registry; `"none"` lifts the bound.

use std::time::Duration;

use guatiao::{FromValue, Schema, ToValue};
use guatiao_intake::Form;
use serde::{Deserialize, Serialize};

use crate::bounds::Limit;

/// Missions one pass removes from an Operation, by default.
pub const DEFAULT_MAX_PER_PASS: u64 = 100;

/// The retention settings as written (`[operation.ID.retention]`).
#[derive(Debug, Clone, PartialEq, Eq, ToValue, FromValue, Schema, Form)]
#[map(deny_unknown_fields)]
pub struct RetentionDefinition {
    /// How long a done or failed Mission is kept after it settled, such as `30d`, `12h`, `90m`
    /// or `45s`. Leave it empty to keep every Mission: nothing is purged unless this is set.
    #[schema(title = "Keep settled Missions for")]
    settled_missions: Option<String>,
    /// Missions one pass removes from this Operation, oldest first; `none` removes every one
    /// that is due.
    #[schema(title = "Most Missions one pass removes")]
    #[map(default = Limit::at(DEFAULT_MAX_PER_PASS))]
    max_per_pass: Limit,
}

impl Default for RetentionDefinition {
    fn default() -> Self {
        Self {
            settled_missions: None,
            max_per_pass: Limit::at(DEFAULT_MAX_PER_PASS),
        }
    }
}

impl RetentionDefinition {
    /// The written values over the defaults.
    ///
    /// # Errors
    ///
    /// Returns a message naming `settled_missions` when it is not a time above zero.
    pub fn resolve(&self) -> Result<RetentionPolicy, String> {
        let settled_missions = match self.settled_missions.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(text) => Some(
                parse_span(text)
                    .map_err(|reason| format!("retention settled_missions: {reason}"))?,
            ),
        };
        Ok(RetentionPolicy {
            settled_missions,
            max_per_pass: self.max_per_pass,
        })
    }
}

/// What an Operation keeps, resolved.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RetentionPolicy {
    /// How long a settled Mission is kept; `None` keeps every one.
    pub settled_missions: Option<Duration>,
    /// Missions one pass removes.
    pub max_per_pass: Limit,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            settled_missions: None,
            max_per_pass: Limit::at(DEFAULT_MAX_PER_PASS),
        }
    }
}

impl RetentionPolicy {
    /// A policy that purges Missions settled `kept` ago, at most `max_per_pass` at a time.
    pub fn keeping(kept: Duration, max_per_pass: Limit) -> Self {
        Self {
            settled_missions: Some(kept),
            max_per_pass,
        }
    }

    /// The Unix time before which a Mission settled is due, at `now`; `None` when nothing is.
    pub fn cutoff(&self, now: f64) -> Option<f64> {
        self.settled_missions.map(|kept| now - kept.as_secs_f64())
    }
}

/// A time as `45s`, `90m`, `12h` or `30d`; a bare number is seconds.
fn parse_span(text: &str) -> Result<Duration, String> {
    let split = text
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(text.len());
    let (digits, unit) = text.split_at(split);
    let count: u64 = digits
        .parse()
        .map_err(|_| format!("{text:?} is not a time: write 45s, 90m, 12h or 30d"))?;
    let seconds = match unit {
        "" | "s" => 1,
        "m" => 60,
        "h" => 3_600,
        "d" => 86_400,
        _ => {
            return Err(format!(
                "{text:?} is not a time: write 45s, 90m, 12h or 30d"
            ));
        }
    };
    match count.checked_mul(seconds) {
        Some(0) => Err(format!("{text:?} must be longer than zero")),
        Some(total) => Ok(Duration::from_secs(total)),
        None => Err(format!("{text:?} is too long")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directorates::m::records::from_toml;

    #[test]
    fn nothing_is_kept_for_a_time_unless_one_is_set() {
        let policy = RetentionDefinition::default().resolve().unwrap();
        assert_eq!(policy.settled_missions, None);
        assert_eq!(policy.cutoff(1_000.0), None);
        assert_eq!(policy.max_per_pass, Limit::at(DEFAULT_MAX_PER_PASS));
    }

    #[test]
    fn a_time_is_read_with_its_unit_and_a_bad_one_is_named() {
        for (text, seconds) in [
            ("45s", 45),
            ("90m", 5_400),
            ("12h", 43_200),
            ("30d", 2_592_000),
        ] {
            let definition: RetentionDefinition =
                from_toml(&format!("settled_missions = {text:?}")).unwrap();
            let policy = definition.resolve().unwrap();
            assert_eq!(policy.settled_missions, Some(Duration::from_secs(seconds)));
            assert_eq!(
                policy.cutoff(10_000_000.0),
                Some(10_000_000.0 - seconds as f64)
            );
        }
        for text in ["0d", "soon", "5w", "-3d"] {
            let definition: RetentionDefinition =
                from_toml(&format!("settled_missions = {text:?}")).unwrap();
            let error = definition.resolve().unwrap_err();
            assert!(error.starts_with("retention settled_missions"), "{error}");
        }
    }

    #[test]
    fn the_bound_is_a_setting_and_none_lifts_it() {
        let definition: RetentionDefinition =
            from_toml("settled_missions = \"1d\"\nmax_per_pass = 7").unwrap();
        assert_eq!(definition.resolve().unwrap().max_per_pass, Limit::at(7));
        let definition: RetentionDefinition =
            from_toml("settled_missions = \"1d\"\nmax_per_pass = \"none\"").unwrap();
        assert_eq!(definition.resolve().unwrap().max_per_pass, Limit::UNBOUNDED);
    }
}
