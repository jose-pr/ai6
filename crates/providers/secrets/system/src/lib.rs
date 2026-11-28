// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `ai6-secret-system`: the `system` secret provider. A secret is an entry of the host's own
//! secret store, named by its `key` under the instance's `service`: Windows Credential Manager
//! on Windows, the Secret Service (through `secret-tool`) on Linux. Other platforms are refused
//! when the instance is built. Calls block; the host calls them off its async runtime.

#![doc = include_str!("../README.md")]
#![deny(unsafe_code)]
#![warn(missing_docs)]

ai6::guatiao::providers!(SystemSecrets);

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod proc;
#[cfg(windows)]
mod windows;

use std::fmt;
use std::sync::Arc;

use ai6::directorates::q::secret_kind::{
    SecretAsk, SecretProvider, SecretRead, SecretStore, SecretStored,
};
use ai6::guatiao::library::ProviderError;
use ai6::guatiao::{Alloc, FromValue, Schema, Secret, Status, ToValue, Value};
use zeroize::Zeroizing;

/// The provider ID a `[secret_provider.<name>]` instance or a secret names.
pub const PROVIDER_ID: &str = "system";

/// One instance's settings, from `[secret_provider.<name>]`; every one has a default.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::ai6::guatiao, deny_unknown_fields)]
pub struct SystemConfig {
    /// The namespace this instance's entries live under, so another program's entries and these
    /// never meet: part of the Credential Manager target name (`<service>/<key>`) and the
    /// `service` attribute of a Secret Service item. Default `ai6`.
    #[schema(title = "Service")]
    #[map(default = "ai6".to_owned())]
    pub service: String,
    /// Linux only: the `secret-tool` program, found on the `PATH` when not a path. Default
    /// `secret-tool`.
    #[schema(title = "Secret Service client")]
    pub program: Option<String>,
    /// Seconds one call to the store may take; a call past it is stopped. Default 30.
    #[schema(title = "A call may take", format = "seconds")]
    #[map(default = 30)]
    pub timeout_secs: u64,
}

impl Default for SystemConfig {
    fn default() -> Self {
        Self {
            service: "ai6".to_owned(),
            program: None,
            timeout_secs: 30,
        }
    }
}

/// Why a store call failed. The text names the operation and an error code, never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreError(pub String);

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StoreError {}

/// A host's secret store: what the provider needs of Credential Manager or the Secret Service.
pub trait Store: Send + Sync {
    /// The value of `key` under `service`; `None` when there is none.
    ///
    /// # Errors
    ///
    /// The store could not be reached or refused.
    fn get(&self, service: &str, key: &str) -> Result<Option<Zeroizing<String>>, StoreError>;

    /// Keeps `value` as `key` under `service`, replacing an entry already there.
    ///
    /// # Errors
    ///
    /// The store could not be reached or refused.
    fn put(&self, service: &str, key: &str, value: &str) -> Result<(), StoreError>;
}

/// Reads and keeps secrets in the host's own secret store.
#[derive(ai6::guatiao::Provider)]
#[provider(
    SecretProvider,
    id = "system",
    name = "System secret store",
    config = SystemConfig,
    crate = ::ai6::guatiao
)]
pub struct SystemSecrets {
    service: String,
    store: Arc<dyn Store>,
}

impl fmt::Debug for SystemSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemSecrets")
            .field("service", &self.service)
            .finish_non_exhaustive()
    }
}

impl SystemSecrets {
    /// A provider over the platform's own store.
    ///
    /// # Errors
    ///
    /// A message for an empty `service` or a zero `timeout_secs`, or for a platform with no
    /// store the provider knows.
    pub fn new(config: SystemConfig) -> Result<Self, String> {
        check(&config)?;
        let store = platform(&config)?;
        Ok(Self {
            service: config.service,
            store,
        })
    }

    /// A provider over `store`, for a test or a host with a store of its own.
    ///
    /// # Errors
    ///
    /// A message for an empty `service`.
    pub fn with_store(service: &str, store: Arc<dyn Store>) -> Result<Self, String> {
        if service.trim().is_empty() {
            return Err("service must name a namespace".to_owned());
        }
        Ok(Self {
            service: service.to_owned(),
            store,
        })
    }
}

impl TryFrom<SystemConfig> for SystemSecrets {
    type Error = ProviderError;

    fn try_from(config: SystemConfig) -> Result<Self, Self::Error> {
        Self::new(config).map_err(|why| ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, &why))
    }
}

fn check(config: &SystemConfig) -> Result<(), String> {
    if config.service.trim().is_empty() {
        return Err("service must name a namespace".to_owned());
    }
    if config.timeout_secs == 0 {
        return Err("timeout_secs must be at least 1".to_owned());
    }
    if config
        .program
        .as_deref()
        .is_some_and(|p| p.trim().is_empty())
    {
        return Err("program must name the secret-tool program".to_owned());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn platform(config: &SystemConfig) -> Result<Arc<dyn Store>, String> {
    Ok(Arc::new(linux::SecretTool::new(
        config.program.as_deref().unwrap_or("secret-tool"),
        std::time::Duration::from_secs(config.timeout_secs),
    )))
}

#[cfg(windows)]
fn platform(config: &SystemConfig) -> Result<Arc<dyn Store>, String> {
    if config.program.is_some() {
        return Err("program is a Linux setting: Windows has no client program".to_owned());
    }
    Ok(Arc::new(windows::CredentialManager))
}

#[cfg(not(any(target_os = "linux", windows)))]
fn platform(config: &SystemConfig) -> Result<Arc<dyn Store>, String> {
    let _ = config;
    Err(
        "the system store is implemented for Windows and Linux only; this platform has not \
         been reproduced"
            .to_owned(),
    )
}

fn failure(status: Status, message: &str) -> ProviderError {
    ProviderError::new(status, message)
}

fn ask_of(value: &Value) -> Result<SecretAsk, ProviderError> {
    let ask = SecretAsk::from_value(value)
        .map_err(|error| failure(Status::GUATIAO_ERR_BAD_VALUE, &error.to_string()))?;
    if let Some(name) = ask.fields.keys().next() {
        return Err(failure(
            Status::GUATIAO_ERR_BAD_VALUE,
            &format!("the system provider takes no field `{name}`"),
        ));
    }
    check_key(&ask.key)?;
    Ok(ask)
}

fn check_key(key: &str) -> Result<(), ProviderError> {
    if key.trim().is_empty() || key.chars().any(char::is_control) {
        return Err(failure(
            Status::GUATIAO_ERR_BAD_VALUE,
            "a secret of the system provider names its entry in `key`, as text with no control \
             character",
        ));
    }
    Ok(())
}

impl SecretProvider for SystemSecrets {
    fn read(&self, ask: &Value) -> Result<Value, ProviderError> {
        self.read_in(ask, Alloc::wiping())
    }

    fn read_in(&self, ask: &Value, alloc: Alloc) -> Result<Value, ProviderError> {
        let ask = ask_of(ask)?;
        let value = self
            .store
            .get(&self.service, &ask.key)
            .map_err(|error| failure(Status::GUATIAO_ERR_INTERNAL, &error.0))?
            .ok_or_else(|| {
                failure(
                    Status::GUATIAO_ERR_NOT_FOUND,
                    &format!("the system store has no entry {:?}", ask.key),
                )
            })?;
        if value.is_empty() {
            return Err(failure(
                Status::GUATIAO_ERR_BAD_VALUE,
                &format!("the system store's entry {:?} is empty", ask.key),
            ));
        }
        SecretRead {
            value: Secret::new(value.as_str().to_owned()),
            revision: None,
        }
        .to_value_in(alloc)
        .map_err(|error| failure(Status::GUATIAO_ERR_ALLOC, &error.to_string()))
    }

    fn fields(&self) -> Result<Value, ProviderError> {
        let mut schema = ai6::guatiao::Map::new();
        schema.set("type", "object");
        schema.set("properties", ai6::guatiao::Map::new());
        schema.set("additionalProperties", false);
        Ok(schema.into())
    }

    fn store(&self, request: &Value) -> Result<Value, ProviderError> {
        let request = SecretStore::from_value(request)
            .map_err(|error| failure(Status::GUATIAO_ERR_BAD_VALUE, &error.to_string()))?;
        if let Some(name) = request.fields.keys().next() {
            return Err(failure(
                Status::GUATIAO_ERR_BAD_VALUE,
                &format!("the system provider takes no field `{name}`"),
            ));
        }
        check_key(&request.key)?;
        if request.expect.is_some() {
            return Err(failure(
                Status::GUATIAO_ERR_BAD_VALUE,
                "the system store keeps no revision, so it cannot check one",
            ));
        }
        if request.value.expose().is_empty() {
            return Err(failure(
                Status::GUATIAO_ERR_BAD_VALUE,
                "a secret to keep is not empty",
            ));
        }
        self.store
            .put(&self.service, &request.key, request.value.expose())
            .map_err(|error| failure(Status::GUATIAO_ERR_INTERNAL, &error.0))?;
        SecretStored::default()
            .to_value_in(Alloc::wiping())
            .map_err(|error| failure(Status::GUATIAO_ERR_ALLOC, &error.to_string()))
    }
}
