//! Presentation of settings and runtime fallbacks at the application boundary.

use serde::{Deserialize, Serialize};

/// How an operator should see a settings report.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
#[derive(guatiao::Schema)]
#[map(rename_all = "snake_case")]
pub enum SettingsClass {
    Configured,
    RiskStatus,
    Fallback,
}

/// A classified settings report. Legacy check-in lists continue to carry their original strings.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize, guatiao::Schema)]
pub struct SettingsNotice {
    /// The reason this notice is shown.
    pub class: SettingsClass,
    /// The effective value and default, or a description of the exposure or fallback.
    pub text: String,
    /// Operation whose settings this notice describes, when it is scoped to one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
}

impl SettingsNotice {
    /// Formats a configured choice. Older data lists carry a sentence about the default.
    pub fn configured(line: impl Into<String>) -> Self {
        let text = line.into();
        let text = text
            .split_once(" is looser than the default ")
            .or_else(|| text.split_once(" is above the default "))
            .and_then(|(setting, default)| {
                let (setting, value) = setting.rsplit_once(' ')?;
                Some(format!("{setting} is set to {value} (default {default})"))
            })
            .unwrap_or_else(|| match text.as_str() {
                "weakening: cables.cross_operation = \"station_grants\"" => {
                    "cables.cross_operation is set to \"station_grants\" (default \"compartments\")"
                        .to_owned()
                }
                _ if text.starts_with("library ") && text.contains(" is pinned by SHA-1 (") => text
                    .replace(
                        " is pinned by SHA-1 (",
                        " pin is set to SHA-1 (default SHA-256): ",
                    )
                    .trim_end_matches(')')
                    .to_owned(),
                _ => {
                    let (setting, description) = text.split_once(": ").unwrap_or((&text, ""));
                    match setting.split_once(" = ") {
                        Some((name, "true")) => {
                            format!("{name} is set to true (default false): {description}")
                        }
                        Some((name, "false")) => {
                            format!("{name} is set to false (default true): {description}")
                        }
                        _ => text,
                    }
                }
            });
        Self {
            class: SettingsClass::Configured,
            text,
            operation: None,
        }
    }

    /// An applied value with a documented default.
    pub fn setting(
        name: &str,
        value: impl std::fmt::Display,
        default: impl std::fmt::Display,
    ) -> Self {
        Self::configured(format!("{name} is set to {value} (default {default})"))
    }

    /// A setting that widens what can be reached.
    pub fn risk(text: impl Into<String>) -> Self {
        Self {
            class: SettingsClass::RiskStatus,
            text: text.into(),
            operation: None,
        }
    }

    /// A setting the application could not apply, or an unasked exposure it found.
    pub fn fallback(text: impl Into<String>) -> Self {
        Self {
            class: SettingsClass::Fallback,
            text: text.into(),
            operation: None,
        }
    }

    /// Formats a line for the process's standard error.
    pub fn log_line(&self, program: &str) -> String {
        let level = if self.class == SettingsClass::Fallback {
            "warning"
        } else {
            "info"
        };
        format!("{program}: {level}: {}", self.text)
    }

    /// Moneypenny's record includes both ordinary settings and exposure reports.
    pub fn assistant(line: &str) -> Self {
        let (setting, description) = line.split_once(": ").unwrap_or((line, ""));
        if let Some((name, value)) = setting.split_once(" = ") {
            if [
                "assistant.allow_elevated",
                "assistant.allow_beside_local_missions",
                "assistant.unsandboxed_scripts",
                "assistant.network",
            ]
            .contains(&name)
            {
                return Self::risk(format!("{name} is set to {value}: {description}"));
            }
            if name.starts_with("assistant.") && value == "true" {
                return Self::configured(format!(
                    "{name} is set to {value} (default false): {description}"
                ));
            }
        }
        if line.starts_with("this Station runs elevated")
            || line.starts_with("assistant.interpreters")
        {
            Self::risk(line)
        } else {
            Self::configured(line)
        }
    }

    /// A bootstrap setting from the existing weakening list.
    pub fn bootstrap(line: &str) -> Self {
        if line.contains("read from the environment variable")
            || line.contains("written inline")
            || line.starts_with("[unex.liaison] plain_beyond_loopback:")
        {
            Self::risk(line)
        } else {
            Self::configured(line)
        }
    }

    /// A report from a SQL location, with the location redacted for display.
    #[cfg(any(feature = "sqlite", feature = "postgres"))]
    pub fn sql(what: &str, location: &str, line: &str) -> Self {
        use crate::directorates::registry::sql;
        let setting = match line {
            "the PostgreSQL connection is not encrypted (sslmode=disable)" => Self::configured(
                "sslmode is set to disable (default verify-full): the connection is unencrypted",
            ),
            "the PostgreSQL server's certificate is not verified (sslmode=require)" => {
                Self::configured(
                    "sslmode is set to require (default verify-full): the server certificate is unchecked",
                )
            }
            _ => Self::risk(line),
        };
        setting.in_context(&format!("the {what} at {}", sql::redact(location)))
    }

    /// Names the scope of a report.
    pub fn in_context(mut self, context: &str) -> Self {
        self.text = format!("{context}: {}", self.text);
        self
    }

    /// An entry from the existing plugin scan report. The scanner's verdict is part of the text.
    pub fn plugin(line: &str) -> Self {
        if line.starts_with("library ") && line.contains(" is not accepted by its pin (") {
            Self::fallback(line)
        } else if line.starts_with("plugin profile is off:")
            || (line.starts_with("library ") && line.contains(" is not pinned ("))
        {
            Self::risk(line)
        } else {
            Self::configured(line)
        }
    }

    /// An entry from the existing Theater report, including reports from older Stations.
    pub fn theater(line: &str) -> Self {
        if line.starts_with("ambient credential on the Theater:") {
            Self::fallback(line)
        } else if line.starts_with("trust_on_first_use:") {
            Self::risk(
                "trust_on_first_use is set to true (default false): the SSH host key is accepted at first contact",
            )
        } else if line.starts_with("cables = \"optional\":") {
            Self::configured(
                "cables is set to \"optional\" (default \"required\"): the Run can start without a Cable endpoint",
            )
        } else {
            Self::configured(line)
        }
    }

    /// A settings line reported by an Agent handler across the plugin boundary.
    pub fn handler(line: &str) -> Self {
        if line.starts_with("unconfined_desk") {
            Self::risk(
                "unconfined_desk is set to true (default false): desk Runs can use the agent's tools, including commands",
            )
        } else if let Some(value) = line.strip_prefix("allowed_tools = ") {
            Self::configured(format!("allowed_tools is set to {value} (default [])"))
        } else if let Some((rule, applies)) = line
            .strip_prefix("allowed_tools adds ")
            .and_then(|line| line.split_once(" to what its "))
        {
            Self::configured(format!(
                "allowed_tools is set to include {rule} (default []): its {applies} it"
            ))
        } else if line.starts_with("client_tools starts") {
            Self::risk(format!(
                "client_tools is set to true (default false): {line}"
            ))
        } else {
            Self::configured(line)
        }
    }

    /// The sealing report mixes widening with trust material the process could not use.
    pub fn sealing(line: &str) -> Self {
        if line.starts_with("this Station pins no root")
            || line.starts_with("this Station is not certified")
            || line.contains("could not")
        {
            Self::fallback(line)
        } else {
            Self::risk(line)
        }
    }
}

/// Writes a classified report as a `tracing` event: a fallback is a warning, a configured choice
/// and a risk status are `info` events, the class in the `status` field. The application owns the
/// subscriber that decides what an operator sees.
pub fn log(program: &str, notice: SettingsNotice) {
    match notice.class {
        SettingsClass::Fallback => {
            tracing::warn!(program, status = "fallback", "{}", notice.text);
        }
        SettingsClass::RiskStatus => {
            tracing::info!(program, status = "risk_status", "{}", notice.text);
        }
        SettingsClass::Configured => {
            tracing::info!(program, status = "configured", "{}", notice.text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambient_credentials_warn_with_the_reason() {
        let notice = SettingsNotice::theater("ambient credential on the Theater: shell login");
        assert_eq!(notice.class, SettingsClass::Fallback);
        assert_eq!(
            notice.log_line("ai6"),
            "ai6: warning: ambient credential on the Theater: shell login"
        );
    }
}
