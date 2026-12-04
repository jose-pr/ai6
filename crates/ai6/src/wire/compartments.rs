//! Compartments as Universal Exports serves and takes them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::StoredRecord;

/// One bound of a compartment's `limits` table as written: a count, a rate, `"none"` or null.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Bound {
    /// A whole number: a count or a size.
    Count(u64),
    /// A rate.
    Fraction(f64),
    /// No bound.
    Unbounded(Unbounded),
    /// The record writes the key as null.
    Unset(()),
}

/// The word that lifts a bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unbounded {
    /// `"none"`.
    None,
}

/// The keys of a compartment's `limits` table, in alphabetical order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitName {
    /// Cables to the compartment in a burst.
    Burst,
    /// The most recipients of one Cable.
    MaxFanout,
    /// Bytes of one text read from a product.
    MaxProductBytes,
    /// Cables a second to the compartment.
    Rate,
    /// Cables from one sender in a burst.
    SenderBurst,
    /// Cables a second from one sender.
    SenderRate,
}

impl LimitName {
    /// The key as the record writes it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Burst => "burst",
            Self::MaxFanout => "max_fanout",
            Self::MaxProductBytes => "max_product_bytes",
            Self::Rate => "rate",
            Self::SenderBurst => "sender_burst",
            Self::SenderRate => "sender_rate",
        }
    }
}

/// A compartment's `limits` table as written: only the keys it sets.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StoredLimits(BTreeMap<LimitName, Bound>);

impl StoredLimits {
    /// The table `record` holds, or `None` when it is not a limits table.
    pub fn of(record: &StoredRecord) -> Option<Self> {
        let text = serde_json::to_string(record).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Sets one bound.
    pub fn set(&mut self, name: LimitName, bound: Bound) {
        self.0.insert(name, bound);
    }

    /// The bounds set, in alphabetical order of their keys.
    pub fn iter(&self) -> impl Iterator<Item = (LimitName, &Bound)> {
        self.0.iter().map(|(name, bound)| (*name, bound))
    }
}

/// One cover or read-in of a compartment, as a person sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntryView {
    /// `operation:ID`, `mission:ID` or a subject.
    pub entry: String,
    /// Whether it includes the Operations under it.
    pub propagate: bool,
}

/// A compartment as a person sees it: a cover or a read-in of what they may not see is neither
/// named nor counted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompartmentView {
    /// Its ID.
    pub id: String,
    /// What it is for.
    pub description: String,
    /// What it grants.
    pub actions: Vec<String>,
    /// The clearance a Run needs for it to apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_clearance: Option<String>,
    /// The stored `limits` table as written; null when the record sets none.
    pub limits: Option<StoredLimits>,
    /// Which of its settings are looser than the defaults.
    pub weakenings: Vec<String>,
    /// What it covers.
    pub covers: Vec<EntryView>,
    /// Who is read in.
    pub read_in: Vec<EntryView>,
    /// A digest of the stored record.
    pub revision: String,
    /// Whether the roster takes edits.
    pub writable: bool,
}

/// The body of `PUT /v1/user/compartments/{id}`: what a person edits; never its covers or
/// read-ins.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompartmentBody {
    /// What it is for.
    pub description: String,
    /// What it grants.
    pub actions: Vec<String>,
    /// The limits it sets.
    pub limits: StoredLimits,
    /// The clearance a Run needs for it to apply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_clearance: Option<String>,
}

/// The body of a cover or read-in: `propagate` defaults to on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryBody {
    /// Whether it includes the Operations under it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub propagate: Option<bool>,
}

/// What a change to a compartment answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompartmentSaved {
    /// The compartment.
    pub id: String,
    /// Which of its settings are looser than the defaults.
    pub weakenings: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CompartmentSettings;

    fn limits(text: &str) -> StoredLimits {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn limits_keep_their_numbers_words_and_nulls() {
        let text = r#"{"burst":null,"max_fanout":5,"rate":2.5,"sender_burst":"none"}"#;
        assert_eq!(serde_json::to_string(&limits(text)).unwrap(), text);
        let shown: Vec<_> = limits(text)
            .iter()
            .map(|(name, bound)| (name.as_str(), serde_json::to_string(bound).unwrap()))
            .collect();
        assert_eq!(
            shown,
            [
                ("burst", "null".to_owned()),
                ("max_fanout", "5".to_owned()),
                ("rate", "2.5".to_owned()),
                ("sender_burst", "\"none\"".to_owned()),
            ]
        );
    }

    #[test]
    fn a_limit_the_vocabulary_lacks_is_not_a_limits_table() {
        assert!(serde_json::from_str::<StoredLimits>(r#"{"loudness":1}"#).is_err());
    }

    #[test]
    fn the_body_a_person_sends_is_read_as_the_compartment_settings() {
        let mut set = StoredLimits::default();
        set.set(LimitName::MaxFanout, Bound::Unbounded(Unbounded::None));
        set.set(LimitName::Rate, Bound::Fraction(2.5));
        set.set(LimitName::Burst, Bound::Count(7));
        let body = CompartmentBody {
            description: "for tests".to_owned(),
            actions: vec!["mission.status".to_owned(), "cable.send".to_owned()],
            limits: set,
            min_clearance: Some("field".to_owned()),
        };
        let record: StoredRecord =
            serde_json::from_str(&serde_json::to_string(&body).unwrap()).unwrap();
        let settings = CompartmentSettings::from_record(&record).unwrap();
        assert_eq!(settings.description, "for tests");
        assert_eq!(settings.actions.len(), 2);
        assert_eq!(settings.limits.max_fanout.get(), None);
        assert_eq!(settings.limits.burst.get(), Some(7));
    }
}
