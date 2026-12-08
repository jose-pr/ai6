//! Pluggable authentication, identity lookup and authorization contracts.
//!
//! The kinds, models and the first-match role authorizer belong to the shared `coqui-access`
//! and `coqui-roles` crates and are re-exported here, so a provider built for any host loads
//! into AI6. This module adds what is AI6's own: the Station, Operation and Theater scope
//! kinds, the action names the gateway checks, the access policy (built-in roles, the chief,
//! Operation roles) and the guards on changing it.

#[cfg(feature = "daemon")]
mod certificate;
mod effective;
pub(super) mod forms;
mod guard;
mod keys;
mod lineage;
mod operation;
mod policy;

#[cfg(test)]
mod builtin_tests;
#[cfg(test)]
mod operation_access_tests;

use core::fmt;

#[cfg(feature = "daemon")]
pub use certificate::{CertificateDirectory, RegistryPins};
pub use coqui_access::{
    AccountInfo, AccountPut, Accounts, Attempt, Authenticator, AuthorizationDecision,
    AuthorizationRequest, Authorizer, Claims, Description, Directory, Factor, KIND_PREFIX, Lookup,
    Offer, Person, PutOutcome, SignInContext, SignInDecision, SignInPolicy, Subject, Verdict,
    Waiting, clients, methods, purposes, takes,
};
pub use coqui_roles::{
    Role, RoleAuthorizer, RoleAuthorizerBuilder, RolePolicy, RolePolicyError, Rule,
};
pub use effective::{CHIEF_ROLE, EffectiveAccess, Explanation, TierKind, compile};
pub use guard::{Editor, Refusal, check_change};
pub use keys::{
    KEY_ID_ATTRIBUTE, KEY_SCOPES_ATTRIBUTE, KeyNarrowed, KeyScope, KeyScopeError,
    clear as clear_key, is_narrowed as is_key_narrowed, key_id, narrow as narrow_to_key,
    permits as key_permits,
};
pub use lineage::Lineage;
pub use operation::{
    AccessSet, OperationAccess, Orphan, RESERVED_ROLES, check_operation_change,
    compile_with_operations, validate_operation_access,
};
pub use policy::{
    AccessPolicy, AncestorLimit, LimitsDef, NOT_DELEGABLE, RoleDef, RuleDef, default_delegable,
    seeded_policy,
};

use crate::bounds::Limit;

/// The resource kinds a role rule may be scoped to in AI6: `station:<id>`, `operation:<id>`,
/// `theater:<id>`, `config:<name>` (the roster every Station reads, the assistant's
/// repositories, the access policy and the accounts), `compartment:<id>`. A rule may also name
/// `*`.
pub const SCOPE_KINDS: [&str; 5] = ["station", "operation", "theater", "config", "compartment"];

/// The scope of the global access policy.
pub const CONFIG_ACCESS: &str = "config:access";

/// The scope of the accounts the gateway manages.
pub const CONFIG_ACCOUNTS: &str = "config:accounts";

/// The actions the gateway checks, for writing roles. `cable.send` and `cable.read` on
/// `operation:<id>` bound what Moneypenny may do with Cables on the person's behalf.
/// `assistant.own_agent` on `config:assistant` lets a person connect their own agent; every seeded
/// role holds it, and a deployment may remove it.
/// `assistant.memory.admin` on `config:assistant` reads another person's memory, audited; a
/// person's own memory needs no action, and nobody changes another's. `access.read` and
/// `access.manage` read and change a policy, at `config:access` (the global one) or
/// `operation:<id>` (that Operation's); `account.manage` manages accounts at
/// `config:accounts`. `config.read` and `config.manage` list and change one configuration
/// family's records at `config:<family>` (`config:charge`). `compartment.read` and
/// `compartment.manage` act on `compartment:<id>`; `plugin.manage` on `config:plugin` approves a
/// provider library a Station found and did not load (held by the chief alone until a role is
/// given it.
/// `compartment.cover` on `operation:<id>` is the Operation's consent to be covered. `memory.write`
/// changes the memory of `operation:<id>`, or of everyone at `config:memory`.
/// `run.context` reads what an agent was given and did in a Run: on `operation:<id>` a
/// Mission's, and with `audit.read` on `config:assistant` another person's conversations with
/// Moneypenny. `mission.verify` gives a verdict on a Mission's outcome. `mission.delete` and `run.delete`
/// delete a settled Mission or Run with everything kept by it (audited); they are held by the chief
/// and the seeded `controller` role, and the default cap withholds them from an Operation's own roles.
/// `charge.converse` attaches a person to a charge's live Run, at `operation:<id>`, `station:<id>` or
/// `config:charge` (M's charge), to read it, prompt it and answer what it asks.
/// `secret.provide` answers an Agent's request for a secret on a Run of `operation:<id>`, and
/// `secret.reveal` takes a value an Agent shows; both are seeded on `controller` alone and
/// withheld from an Operation's own roles by the default cap.
pub const ACTIONS: &[&str] = &[
    "access.manage",
    "access.read",
    "account.manage",
    "agent.configure",
    "agent.read",
    "approval.class",
    "approval.decide",
    "assistant.memory.admin",
    "assistant.own_agent",
    "audit.read",
    "cable.read",
    "cable.send",
    "charge.converse",
    "compartment.cover",
    "compartment.manage",
    "compartment.read",
    "config.manage",
    "config.read",
    "issue.comment",
    "issue.create",
    "issue.link",
    "issue.update",
    "memory.write",
    "mission.control",
    "mission.create",
    "mission.delete",
    "mission.read",
    "mission.review",
    "mission.status",
    "mission.verify",
    "plugin.manage",
    "pool.manage",
    "pool.read",
    "product.read",
    "roster.manage",
    "roster.read",
    "run.context",
    "run.delete",
    "run.input",
    "run.read",
    "secret.provide",
    "secret.reveal",
    "station.configure",
    "station.enroll",
    "station.read",
];

/// The actions that mean something on a Station, at `station:<id>`.
pub const STATION_ACTIONS: &[&str] = &[
    "audit.read",
    "charge.converse",
    "station.configure",
    "station.enroll",
    "station.read",
];

/// The actions that mean something on an Operation: a role bound at `operation:<id>` grants
/// only these there, and an Operation's own roles may hold only these.
pub const OPERATION_ACTIONS: &[&str] = &[
    "access.manage",
    "access.read",
    "agent.configure",
    "agent.read",
    "approval.class",
    "approval.decide",
    "audit.read",
    "cable.read",
    "cable.send",
    "charge.converse",
    "compartment.cover",
    "issue.comment",
    "issue.create",
    "issue.link",
    "issue.update",
    "memory.write",
    "mission.control",
    "mission.create",
    "mission.delete",
    "mission.read",
    "mission.review",
    "mission.status",
    "mission.verify",
    "pool.manage",
    "pool.read",
    "product.read",
    "run.context",
    "run.delete",
    "run.input",
    "run.read",
    "secret.provide",
    "secret.reveal",
];

/// A role authorizer builder that accepts AI6's scope kinds and no others.
pub fn role_authorizer() -> RoleAuthorizerBuilder {
    RoleAuthorizer::builder().scope_kinds(SCOPE_KINDS)
}

/// Why an access policy could not be read or compiled.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AccessPolicyError(String);

impl fmt::Display for AccessPolicyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl core::error::Error for AccessPolicyError {}

/// Reads an access policy written in `format`: `[role.<name>]` tables with `actions`, then
/// `[[rule]]` entries binding a `subject` to a `role` at a `scope`, tried in order, and the
/// top-level `chief` and `delegable` lists (shown in TOML; JSON and YAML hold the same keys). A
/// rule on an Operation also reaches every Operation under
/// it unless it sets `propagate = false`; `[limits] ancestors` bounds the Operations above a
/// resource one request may name (64 by default, `"none"` for no bound), and a request past
/// it is an error, never a denial. The result has no host chief.
///
/// # Errors
///
/// Returns an error when the text is over `max_bytes` (`[provider] access_policy_bytes`), is
/// not the policy format, or names a role, subject or scope the policy refuses ([`compile`]).
pub fn access_from_text(
    format: crate::bootstrap::format::Format,
    source: &str,
    max_bytes: Limit,
) -> Result<EffectiveAccess, AccessPolicyError> {
    compile(&AccessPolicy::from_text(format, source, max_bytes)?, &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bootstrap::format::Format;

    fn person(id: &str, name: &str, groups: &[&str]) -> Person {
        Person {
            id: id.to_owned(),
            name: name.to_owned(),
            groups: groups.iter().map(|group| (*group).to_owned()).collect(),
            ..Person::default()
        }
    }

    fn request(person: Person, action: &str, resource: &str) -> AuthorizationRequest {
        AuthorizationRequest {
            person,
            action: action.to_owned(),
            resource: resource.to_owned(),
            ancestors: Vec::new(),
        }
    }

    #[test]
    fn role_policy_scopes_roles_and_defaults_to_deny() {
        let policy = access_from_text(
            Format::Toml,
            r#"
                [role.viewer]
                actions = ["mission.read", "transcript.read"]

                [role.operator]
                actions = ["mission.read", "run.input", "run.kill"]

                [[rule]]
                subject = "group:field"
                scope = "operation:G"
                role = "viewer"

                [[rule]]
                subject = "person:person-ops"
                scope = "operation:G"
                role = "operator"
            "#,
            Limit::UNBOUNDED,
        )
        .unwrap();
        let debug = format!("{policy:?}");
        assert!(!debug.contains("person-ops"));
        assert!(!debug.contains("field"));
        let viewer = person("person-viewer", "viewer", &["field"]);
        let operator = person("person-ops", "operator", &[]);
        let allowed = |person: &Person, action: &str, resource: &str| {
            policy
                .authorize(request(person.clone(), action, resource))
                .unwrap()
                .allowed
        };
        assert!(allowed(&viewer, "mission.read", "operation:G"));
        assert!(!allowed(&viewer, "run.input", "operation:G"));
        assert!(!allowed(&viewer, "mission.read", "operation:L"));
        assert!(allowed(&operator, "run.input", "operation:G"));
        assert!(!allowed(&operator, "run.input", "operation:L"));
        assert!(!allowed(
            &person("unlisted", "unlisted", &[]),
            "mission.read",
            "operation:G"
        ));
    }

    #[test]
    fn any_signed_in_gives_the_viewer_role_to_a_person_in_no_group_and_not_to_an_anonymous_caller()
    {
        let policy = access_from_text(
            Format::Toml,
            r#"
                [role.viewer]
                actions = ["mission.read"]

                [[rule]]
                subject = "any:signed-in"
                scope = "*"
                role = "viewer"
            "#,
            Limit::UNBOUNDED,
        )
        .unwrap();
        let allowed = |person: Person| {
            policy
                .authorize(request(person, "mission.read", "operation:G"))
                .unwrap()
                .allowed
        };
        assert!(allowed(person("person-lone", "lone", &[])));
        assert!(!allowed(Person::default()), "an empty id is not signed in");
        assert!(!allowed(Person {
            name: "anonymous".to_owned(),
            ..Person::default()
        }));
    }

    #[test]
    fn a_rule_on_a_parent_operation_reaches_its_children_unless_it_does_not_propagate() {
        let policy = access_from_text(
            Format::Toml,
            r#"
                [role.viewer]
                actions = ["mission.read"]

                [[rule]]
                subject = "account:viewer"
                scope = "operation:P"
                role = "viewer"

                [[rule]]
                subject = "account:guest"
                scope = "operation:P"
                role = "viewer"
                propagate = false

                [limits]
                ancestors = 1
            "#,
            crate::Limit::UNBOUNDED,
        )
        .unwrap();
        let under = |name: &str, ancestors: &[&str]| {
            policy.authorize(AuthorizationRequest {
                ancestors: ancestors.iter().map(|scope| (*scope).to_owned()).collect(),
                ..request(person(name, name, &[]), "mission.read", "operation:G")
            })
        };
        assert!(under("viewer", &["operation:P"]).unwrap().allowed);
        assert!(!under("guest", &["operation:P"]).unwrap().allowed);
        assert!(
            under("viewer", &["operation:P", "operation:ROOT"]).is_err(),
            "past [limits] ancestors is an error"
        );
        let unbounded = crate::Limit::UNBOUNDED;
        assert!(
            access_from_text(Format::Toml, "[limits]\nancestors = \"many\"", unbounded).is_err()
        );
        assert!(
            access_from_text(Format::Toml, "[limits]\nancestors = \"none\"", unbounded).is_ok()
        );
    }

    /// What `[limits] ancestors` accepts, as the compiled policy's answer to three ancestors, read
    /// from JSON and from a stored record.
    fn ancestors_outcome(json: &str) -> String {
        let text = format!(
            r#"{{"role":{{"v":{{"actions":["mission.read"]}}}},"rule":[{{"subject":"account:v","scope":"operation:P","role":"v"}}],"limits":{{"ancestors":{json}}}}}"#
        );
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        let via_serde =
            serde_json::from_value::<AccessPolicy>(value.clone()).map_err(|e| e.to_string());
        let via_record = crate::directorates::m::config::StoredRecord::from_serde(&value)
            .and_then(|record| AccessPolicy::from_record(&record).map_err(|e| e.to_string()));
        let outcome = |policy: Result<AccessPolicy, String>| match policy {
            Err(_) => "refused at read".to_owned(),
            Ok(policy) => match compile(&policy, &[]) {
                Err(_) => "refused at compile".to_owned(),
                Ok(access) => {
                    let three = access.authorize(AuthorizationRequest {
                        ancestors: ["operation:A", "operation:B", "operation:C"]
                            .map(str::to_owned)
                            .to_vec(),
                        ..request(person("v", "v", &[]), "mission.read", "operation:G")
                    });
                    match three {
                        Ok(_) => "three ancestors allowed".to_owned(),
                        Err(_) => "three ancestors refused".to_owned(),
                    }
                }
            },
        };
        let serde = outcome(via_serde);
        let record = outcome(via_record);
        assert_eq!(serde, record, "{json}: JSON and the stored record agree");
        serde
    }

    #[test]
    fn limits_ancestors_accepts_a_whole_number_or_none_and_refuses_the_rest() {
        let table = [
            ("1", "three ancestors refused"),
            ("3", "three ancestors allowed"),
            ("0", "three ancestors refused"),
            ("\"none\"", "three ancestors allowed"),
            ("null", "three ancestors allowed"),
            ("\"many\"", "refused at read"),
            ("-1", "refused at read"),
            ("1.5", "refused at read"),
            ("3.0", "refused at read"),
            ("4294967296", "refused at read"),
            ("true", "refused at read"),
            ("[1]", "refused at read"),
        ];
        for (json, expected) in table {
            assert_eq!(ancestors_outcome(json), expected, "ancestors = {json}");
        }
        // Written back, a lifted bound stays the word and a count stays a number.
        for (limits, text) in [
            (AncestorLimit::Unbounded, r#"{"ancestors":"none"}"#),
            (AncestorLimit::At(2), r#"{"ancestors":2}"#),
        ] {
            let def = LimitsDef {
                ancestors: Some(limits),
            };
            assert_eq!(serde_json::to_string(&def).unwrap(), text);
            assert_eq!(serde_json::from_str::<LimitsDef>(text).unwrap(), def);
        }
    }

    #[test]
    fn a_policy_reads_the_same_from_toml_json_and_yaml_and_refuses_one_in_the_wrong_format() {
        let toml = "chief = [\"account:boss\"]\n[role.viewer]\nactions = [\"mission.read\"]\n\
                    [[rule]]\nsubject = \"account:ann\"\nscope = \"operation:G\"\nrole = \"viewer\"\n\
                    propagate = false\n[limits]\nancestors = \"none\"\n";
        let json = r#"{"chief":["account:boss"],"role":{"viewer":{"actions":["mission.read"]}},
            "rule":[{"subject":"account:ann","scope":"operation:G","role":"viewer","propagate":false}],
            "limits":{"ancestors":"none"}}"#;
        let yaml = "chief: [account:boss]\nrole:\n  viewer:\n    actions: [mission.read]\nrule:\n  \
                    - subject: account:ann\n    scope: operation:G\n    role: viewer\n    \
                    propagate: false\nlimits:\n  ancestors: none\n";
        let read = |format, text: &str| AccessPolicy::from_text(format, text, Limit::UNBOUNDED);
        let expected = read(Format::Toml, toml).unwrap();
        assert_eq!(read(Format::Json, json).unwrap(), expected);
        assert_eq!(read(Format::Yaml, yaml).unwrap(), expected);
        assert!(read(Format::Json, toml).is_err());
        let access = access_from_text(Format::Yaml, yaml, Limit::UNBOUNDED).unwrap();
        let ann = person("ann-id", "ann", &[]);
        let decision = access
            .authorize(request(ann, "mission.read", "operation:G"))
            .unwrap();
        assert!(decision.allowed);
    }

    #[test]
    fn role_policy_rejects_unknown_roles_and_unrecognized_scopes() {
        assert!(
            access_from_text(
                Format::Toml,
                "[[rule]]\nsubject='account:007'\nscope='operation:G'\nrole='missing'",
                Limit::UNBOUNDED
            )
            .is_err()
        );
        assert!(access_from_text(Format::Toml,
            "[role.viewer]\nactions=['mission.read']\n[[rule]]\nsubject='account:007'\nscope='universe:all'\nrole='viewer'", Limit::UNBOUNDED
        )
        .is_err());
        assert!(
            access_from_text(Format::Toml, "[role.viewer]\nunknown = 1", Limit::UNBOUNDED).is_err()
        );
        let oversized = " ".repeat(1024 * 1024 + 1);
        assert!(access_from_text(Format::Toml, &oversized, Limit::at(1024 * 1024)).is_err());
        assert!(access_from_text(Format::Toml, &oversized, Limit::UNBOUNDED).is_ok());
    }

    #[test]
    fn role_policy_can_limit_station_administration_to_one_station() {
        let policy = access_from_text(
            Format::Toml,
            r#"
                [role.station-admin]
                actions = ["station.read", "station.configure", "audit.read"]

                [[rule]]
                subject = "account:operator"
                scope = "station:station-a"
                role = "station-admin"
            "#,
            Limit::UNBOUNDED,
        )
        .unwrap();
        let operator = person("operator-id", "operator", &[]);
        let allowed = |resource: &str| {
            policy
                .authorize(request(operator.clone(), "station.configure", resource))
                .unwrap()
                .allowed
        };
        assert!(allowed("station:station-a"));
        assert!(!allowed("station:station-b"));
        assert!(!allowed("operation:station-a"));
    }

    #[test]
    fn every_scope_kind_is_accepted_by_the_ai6_authorizer() {
        for kind in SCOPE_KINDS {
            let policy = format!(
                "[role.r]\nactions=['mission.read']\n[[rule]]\nsubject='account:a'\nscope='{kind}:x'\nrole='r'"
            );
            assert!(
                access_from_text(Format::Toml, &policy, Limit::UNBOUNDED).is_ok(),
                "{kind}"
            );
        }
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn the_shared_kind_names_are_the_ones_ai6_hosts() {
        use guatiao::library::Kind;

        assert_eq!(<dyn Authenticator>::NAME, "coqui_authenticator");
        assert_eq!(<dyn Directory>::NAME, "coqui_directory");
        assert_eq!(<dyn Authorizer>::NAME, "coqui_authorizer");
        assert_eq!(<dyn Accounts>::NAME, "coqui_accounts");
        assert_eq!(<dyn SignInPolicy>::NAME, "coqui_sign_in_policy");
    }

    #[cfg(feature = "daemon")]
    #[test]
    fn guatiao_mock_loads_and_serves_all_access_kinds() {
        use guatiao::Provider;
        use guatiao::library::ProviderError;

        #[derive(Default, Provider)]
        #[provider(Authenticator, Directory, Authorizer)]
        struct MockAccess;

        impl Authenticator for MockAccess {
            fn authenticate(&self, attempt: Attempt) -> Result<Verdict, ProviderError> {
                if attempt.name.as_deref() == Some("007")
                    && attempt.secret.as_deref() == Some("secret")
                {
                    Ok(Verdict::Valid(Lookup {
                        by: "name".to_owned(),
                        value: "007".to_owned(),
                        ..Default::default()
                    }))
                } else {
                    Ok(Verdict::Invalid)
                }
            }
        }

        impl Directory for MockAccess {
            fn lookup(&self, lookup: Lookup) -> Result<Option<Person>, ProviderError> {
                Ok(
                    (lookup.by == "name" && lookup.value == "007").then(|| Person {
                        display_name: Some("James Bond".to_owned()),
                        email: Some("007@example.invalid".to_owned()),
                        ..person("person-007", "007", &["field"])
                    }),
                )
            }
        }

        impl Authorizer for MockAccess {
            fn authorize(
                &self,
                request: AuthorizationRequest,
            ) -> Result<AuthorizationDecision, ProviderError> {
                let allowed = request.action == "mission.read"
                    && request.resource == "operation:G"
                    && request.person.groups.iter().any(|group| group == "field");
                Ok(AuthorizationDecision {
                    allowed,
                    ..AuthorizationDecision::default()
                })
            }
        }

        crate::guatiao::local_providers!(
            id = "ai6-access-test-providers",
            version = "0.0.0",
            providers = [MockAccess]
        );

        let mut registry = guatiao::library::Registry::new("ai6-access-test", "0.0.0");
        registry
            .register_local("ai6-access-test-providers", library)
            .unwrap();
        let plugins = crate::station::plugins::Plugins::from_registry(registry);

        let authenticators = plugins.authenticators();
        let directories = plugins.directories();
        let authorizers = plugins.authorizers();
        assert_eq!(authenticators.len(), 1);
        assert_eq!(directories.len(), 1);
        assert_eq!(authorizers.len(), 1);

        let authenticator = plugins.authenticator(&authenticators[0].id, None).unwrap();
        let directory = plugins.directory(&directories[0].id, None).unwrap();
        let authorizer = plugins.authorizer(&authorizers[0].id, None).unwrap();
        let Verdict::Valid(lookup) = authenticator
            .authenticate(Attempt {
                name: Some("007".to_owned()),
                secret: Some("secret".to_owned()),
                ..Attempt::default()
            })
            .unwrap()
        else {
            panic!("the mock Authenticator should accept the test credentials");
        };
        let person = directory.lookup(lookup).unwrap().unwrap();
        assert!(
            authorizer
                .authorize(request(person.clone(), "mission.read", "operation:G"))
                .unwrap()
                .allowed
        );
        assert!(
            !authorizer
                .authorize(request(person, "run.input", "operation:G"))
                .unwrap()
                .allowed
        );
    }
}
