//! Trackers: the Registry's contract with an issue tracker for reading, commenting,
//! labelling and creating issues.
//!
//! A [`Tracker`] is the second kind a tracker provider serves beside [`Source`]. The
//! provider is built from the same `sources.<name>` settings table, so one table and one
//! token configure both. Every call is blocking and names its issue by the provider-local
//! item ID a [`SourceItem`] carries (`owner/repo#12`, `GUA-12`).
//!
//! [`Source`]: super::sources::Source
//! [`SourceItem`]: super::sources::SourceItem

use guatiao::FromValue;

/// A tracker provider's settings from an instance's table, through a Guatiao value, so one
/// declaration on the settings' type gives its parsing, its defaults and its schema. A refusal
/// names the key, never the value.
///
/// # Errors
///
/// Returns a message naming the first key that is unknown or not acceptable.
pub fn settings_from_table<T: FromValue>(table: toml::Table) -> Result<T, String> {
    let value = guatiao_serde::from_serde(toml::Value::Table(table))
        .map_err(|error: toml::de::Error| error.to_string())?;
    T::from_value(&value).map_err(|error| error.to_string())
}

pub use ai6_api::tracker::*;
