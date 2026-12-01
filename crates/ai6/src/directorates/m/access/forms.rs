//! The named access records and the inputs for the two account dialogs.

use guatiao::{FromValue, Schema, ToValue};
use guatiao_intake::Form;

use super::RoleDef;

#[derive(FromValue, ToValue, Schema, Form)]
pub(crate) struct NamedRole {
    #[schema(title = "Name")]
    name: String,
    #[map(flatten)]
    #[form(nested)]
    role: RoleDef,
}

#[derive(FromValue, ToValue, Schema, Form)]
pub(crate) struct NewAccount {
    #[schema(title = "Account name")]
    name: String,
}

#[derive(FromValue, ToValue, Schema, Form)]
pub(crate) struct AccountGroups {
    /// The groups as a comma-separated list, trimmed before the account update.
    #[schema(title = "Comma separated")]
    groups: String,
}
