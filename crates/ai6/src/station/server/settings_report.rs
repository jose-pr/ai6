//! Station settings reports at startup, after a live revision, and in check-in.

use std::collections::BTreeSet;

use super::{DaemonState, agents};
use crate::station::settings_status::{SettingsNotice, log};

pub(super) fn refresh(state: &DaemonState) {
    let notices = collect(state);
    state.config.update_settings_status(notices);
}

fn collect(state: &DaemonState) -> BTreeSet<SettingsNotice> {
    let roster = &state.roster;
    let mut notices = BTreeSet::new();
    notices.extend(
        state
            .station
            .bootstrap_weakened
            .iter()
            .map(|line| SettingsNotice::bootstrap(line)),
    );
    notices.extend(state.station.tls_weakened.iter().map(|line| {
        SettingsNotice::configured(line.replacen(" = ", " is set to ", 1)).in_context("Station TLS")
    }));
    notices.extend(state.station.limits().weakenings().into_iter().map(|line| {
        if line.starts_with("station.secrets.redact_retained")
            || line.starts_with("station.ledger.redact_issued_secrets")
            || line.starts_with("station.peers.pin = true")
        {
            SettingsNotice::risk(line)
        } else {
            SettingsNotice::configured(line)
        }
    }));
    notices.extend(
        state
            .station
            .limits()
            .overlays
            .weakenings()
            .into_iter()
            .map(SettingsNotice::configured),
    );
    notices.extend(
        state
            .config
            .registry_and_cable_weakenings()
            .into_iter()
            .map(SettingsNotice::configured),
    );
    notices.extend(
        roster
            .settings()
            .weakenings()
            .into_iter()
            .map(SettingsNotice::configured),
    );
    notices.extend(
        crate::station::sources::intake_non_defaults(roster)
            .into_iter()
            .map(SettingsNotice::configured),
    );
    if let Ok(compartments) = state.config.compartments() {
        notices.extend(
            compartments
                .iter()
                .flat_map(|entry| entry.weakenings())
                .map(SettingsNotice::configured),
        );
    }
    notices.extend(agents::handler_notices(&state.plugins, roster));
    if let Some(vault) = state.station.credentials.accounts.logins.vault() {
        notices.extend(
            vault
                .weakenings(super::unix_now())
                .iter()
                .map(|line| SettingsNotice::sealing(line)),
        );
    }
    notices.extend(
        state
            .plugins
            .scan_summary()
            .weakened
            .iter()
            .map(|line| SettingsNotice::plugin(line)),
    );
    notices.extend(
        state
            .station
            .credentials
            .weakenings()
            .into_iter()
            .map(|line| {
                if line.contains("read from the environment variable")
                    || line.contains("written inline")
                {
                    SettingsNotice::risk(line)
                } else {
                    SettingsNotice::configured(line)
                }
            }),
    );
    for (name, review) in roster.reviews() {
        let scope = format!("Review {name:?}");
        notices.extend(
            review
                .weakenings()
                .into_iter()
                .map(|line| SettingsNotice::configured(line).in_context(&scope)),
        );
    }
    for operation in roster.operations() {
        let scope = format!("Operation {:?}", operation.id);
        notices.extend(operation.harness.weakenings().into_iter().map(|line| {
            if line.starts_with("harness.project_settings") {
                SettingsNotice::risk(line).in_context(&scope)
            } else {
                SettingsNotice::configured(line).in_context(&scope)
            }
        }));
        notices.extend(operation.vetting.weakenings().into_iter().map(|line| {
            let notice = if [
                "vetting is off:",
                "duplicates:",
                "budget:",
                "screening:",
                "html_comments:",
                "review:",
            ]
            .iter()
            .any(|prefix| line.starts_with(prefix))
            {
                SettingsNotice::risk(line)
            } else {
                SettingsNotice::configured(line)
            };
            notice.in_context(&format!("{scope} vetting"))
        }));
    }
    notices.extend(
        crate::station::issues::weakenings(roster)
            .into_iter()
            .map(|line| {
                if line.contains(" reopens a settled item")
                    || line.contains(" decide green ink by a comment")
                {
                    SettingsNotice::risk(line)
                } else {
                    SettingsNotice::configured(line.replace(" issues is weakened:", ":"))
                }
            }),
    );
    #[cfg(feature = "cables-mcp")]
    notices.extend(
        super::green_ink::weakenings(roster)
            .into_iter()
            .map(|line| {
                if line.starts_with("Agent ") {
                    SettingsNotice::risk(line.replace(" green ink is weakened:", " green ink:"))
                } else {
                    SettingsNotice::configured(
                        line.replace(" green ink is weakened:", " green ink:"),
                    )
                }
            }),
    );
    #[cfg(feature = "publisher")]
    notices.extend(
        super::assistant::weakenings(roster)
            .iter()
            .map(|line| SettingsNotice::assistant(line)),
    );
    if let Some(catalog) = state.station.credentials.catalog() {
        for pool in catalog.pools() {
            notices.extend(pool.weakenings().into_iter().map(SettingsNotice::risk));
            for account in pool.accounts() {
                notices.extend(account.weakening(pool.id()).map(SettingsNotice::risk));
            }
        }
    }
    for theater in state.station.theaters.reachable() {
        notices.extend(theater.weakenings().iter().map(|line| {
            SettingsNotice::theater(line).in_context(&format!("Theater {:?}", theater.id))
        }));
    }
    let operation_prefixes: Vec<_> = roster
        .operations()
        .map(|operation| {
            (
                format!("Operation {:?}", operation.id),
                operation.id.as_str(),
            )
        })
        .collect();
    notices
        .into_iter()
        .map(|mut notice| {
            notice.operation = operation_prefixes.iter().find_map(|(prefix, id)| {
                let rest = notice.text.strip_prefix(prefix.as_str())?;
                (rest.starts_with(' ') || rest.starts_with(':')).then(|| (*id).to_owned())
            });
            notice
        })
        .collect()
}

pub(super) fn log_changes(previous: &BTreeSet<SettingsNotice>, current: &BTreeSet<SettingsNotice>) {
    for notice in current {
        if !previous.contains(notice) {
            log("ai6", notice.clone());
        }
    }
}
