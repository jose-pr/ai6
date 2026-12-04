//! `ai6ctl access` and `ai6ctl accounts`: the access policy and the accounts, through the
//! gateway's routes. A refusal prints the gateway's reason.

use ai6::wire::access::{
    AccessView, AccountBody, AccountChanged, AccountView, Changed, Checked, ChiefBody,
    DelegableBody, OperationView, PinsBody, PinsView, RoleView, RuleBody, RulesBody,
    SignInPolicyBody, SignInPolicyChanged, SignInPolicyView,
};
use ai6::{PinMatch, RoleDef, RuleDef};
use clap::Subcommand;
use reqwest::{Client, Method, Url};
use serde::{Deserialize, Serialize};

use crate::plain;

#[derive(Debug, Subcommand)]
pub(crate) enum AccessCommand {
    /// Show the access policy (needs access.read): roles, ordered rules, the delegation cap
    /// and the chief list; or an Operation's own policy.
    Show {
        /// Show this Operation's own policy instead of the global one.
        #[arg(long)]
        operation: Option<String>,
    },
    /// Set or remove a role.
    Role {
        #[command(subcommand)]
        command: RoleCommand,
    },
    /// Export or import the ordered rule list as a cfg, toml, json or yaml file.
    Rules {
        #[command(subcommand)]
        command: RulesCommand,
    },
    /// Set the delegation cap (global only): the Operation actions an Operation's roles may hold.
    Delegable {
        #[command(subcommand)]
        command: DelegableCommand,
    },
    /// Set the stored chief list (chief only).
    Chief {
        #[command(subcommand)]
        command: ChiefCommand,
    },
    /// Read or change which methods a sign-in may use, from where (needs access.read and
    /// access.manage at config:access). A key holding access.manage reaches it however the policy
    /// reads, so a policy that offers no sign-in is changed back here.
    SignIn {
        #[command(subcommand)]
        command: SignInCommand,
    },
    /// Explain whether a subject may take an action on a resource, and by which rule.
    Check {
        /// account:NAME, person:ID or group:NAME.
        subject: String,
        /// The action, such as mission.create.
        action: String,
        /// operation:ID, station:ID, config:NAME or *.
        resource: String,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum RoleCommand {
    /// Make or replace a role (needs access.manage).
    Set {
        /// The role's name.
        name: String,
        /// Its actions, comma separated.
        #[arg(long, value_delimiter = ',', required = true)]
        actions: Vec<String>,
        /// What it is for.
        #[arg(long)]
        description: Option<String>,
        /// Change this Operation's own policy instead of the global one.
        #[arg(long)]
        operation: Option<String>,
    },
    /// Delete a role no rule names.
    Remove {
        /// The role's name.
        name: String,
        /// Change this Operation's own policy instead of the global one.
        #[arg(long)]
        operation: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum RulesCommand {
    /// Write the rule list, with the revision it was read at, to FILE.
    Export {
        /// The file to write; its extension (cfg, toml, json, yaml, yml) names the format unless
        /// `-o` does.
        file: std::path::PathBuf,
        /// This Operation's rules instead of the global ones.
        #[arg(long)]
        operation: Option<String>,
        /// How to write the file, whatever its name.
        #[arg(short = 'o', long, value_enum)]
        output: Option<crate::resources::Output>,
    },
    /// Replace the whole rule list with FILE's, refused when the policy changed since it was
    /// exported. FILE is read in the format its extension names (cfg, toml, json, yaml, yml).
    Import {
        /// A file `rules export` wrote, edited.
        file: std::path::PathBuf,
        /// This Operation's rules instead of the global ones.
        #[arg(long)]
        operation: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum DelegableCommand {
    /// Set the cap to these actions, comma separated.
    Set {
        /// The Operation actions.
        #[arg(value_delimiter = ',', required = true)]
        actions: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum SignInCommand {
    /// Show the stored policy and whether it offers any sign-in.
    Show,
    /// Store a policy and put it in force.
    Set {
        /// The policy provider (default: the one that reads ordered rules).
        #[arg(long)]
        provider: Option<String>,
        /// A JSON file holding the provider's configuration.
        #[arg(long, value_name = "FILE")]
        config: Option<std::path::PathBuf>,
        /// The revision `show` printed: sent as it is, so a change since is refused (409);
        /// default: the revision read now.
        #[arg(long)]
        revision: Option<String>,
    },
    /// Remove the stored policy: each configured method alone is enough again.
    Clear {
        /// The revision `show` printed; default: the revision read now.
        #[arg(long)]
        revision: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum ChiefCommand {
    /// Make exactly these subjects the stored chief list.
    Set {
        /// Subjects: account:NAME, person:ID or group:NAME.
        #[arg(required = true)]
        subjects: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum AccountsCommand {
    /// List the accounts (needs account.manage).
    List,
    /// Make an account; its password is printed once.
    Create {
        /// The account name.
        name: String,
        /// Its groups, comma separated (also needs access.manage).
        #[arg(long, value_delimiter = ',')]
        groups: Vec<String>,
    },
    /// Refuse an account.
    Disable {
        /// The account name.
        name: String,
    },
    /// Accept a disabled account again.
    Enable {
        /// The account name.
        name: String,
    },
    /// Replace an account's groups (also needs access.manage).
    Groups {
        /// The account name.
        name: String,
        /// The groups, comma separated.
        #[arg(value_delimiter = ',')]
        groups: Vec<String>,
    },
    /// Set a new password; it is printed once, to stdout only.
    ResetPassword {
        /// The account name.
        name: String,
    },
    /// Show an account's certificate pins and explicit map, or change them (needs
    /// account.manage); removals are made first.
    Pins {
        /// The account name.
        name: String,
        /// A pin to add: `sha256:<hex>` (a certificate) or `spki-sha256:<hex>` (its public key).
        #[arg(long)]
        add: Vec<String>,
        /// A pin to take away.
        #[arg(long)]
        remove: Vec<String>,
        /// A certificate field that names the account, as `field=value`, such as
        /// `san.email=alice@example.org`.
        #[arg(long)]
        map_add: Vec<String>,
        /// An explicit map entry to take away, as `field=value`.
        #[arg(long)]
        map_remove: Vec<String>,
    },
}

/// Each `field=value` as a map entry.
fn map_entries(list: &[String]) -> Result<Vec<PinMatch>, String> {
    list.iter()
        .map(|text| {
            text.split_once('=')
                .map(|(field, value)| PinMatch {
                    field: field.to_owned(),
                    value: value.to_owned(),
                })
                .ok_or_else(|| format!("{} is not field=value", plain(text)))
        })
        .collect()
}

/// The rule list as a file holds it.
#[derive(Debug, Serialize, Deserialize)]
struct RulesFile {
    revision: String,
    #[serde(default, rename = "rule")]
    rules: Vec<RuleEntry>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleEntry {
    subject: String,
    scope: String,
    role: String,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    propagate: bool,
}

const fn yes() -> bool {
    true
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_true(value: &bool) -> bool {
    *value
}

pub(crate) fn url(server: &Url, segments: &[&str]) -> Result<Url, String> {
    let mut url = server.clone();
    url.path_segments_mut()
        .map_err(|_| "Universal Exports URL cannot contain path segments".to_owned())?
        .extend(["v1", "user"])
        .extend(segments);
    Ok(url)
}

/// The route of the global policy, or of one Operation's.
fn policy_path<'a>(operation: Option<&'a str>, tail: &[&'a str]) -> Vec<&'a str> {
    let mut path = match operation {
        Some(operation) => vec!["operations", operation, "access"],
        None => vec!["access"],
    };
    path.extend(tail);
    path
}

/// Sends and reads a gateway route's typed bodies.
pub(crate) async fn exchange_typed<T: serde::de::DeserializeOwned>(
    client: &Client,
    token: &str,
    method: Method,
    url: Url,
    revision: Option<&str>,
    body: Option<&impl Serialize>,
) -> Result<T, String> {
    exchange_typed_or(
        client,
        token,
        (method, url, revision),
        body,
        "Universal Exports sent an invalid reply",
    )
    .await
}

/// [`exchange_typed`] with the words a reply of the wrong shape is reported in.
pub(crate) async fn exchange_typed_or<T: serde::de::DeserializeOwned>(
    client: &Client,
    token: &str,
    (method, url, revision): (Method, Url, Option<&str>),
    body: Option<&impl Serialize>,
    invalid: &str,
) -> Result<T, String> {
    exchange_response(client, token, method, url, revision, body)
        .await?
        .json()
        .await
        .map_err(|_| invalid.to_owned())
}

/// Sends a request whose reply says nothing the command uses; a refusal is the gateway's reason.
pub(crate) async fn exchange_unit(
    client: &Client,
    token: &str,
    method: Method,
    url: Url,
    body: Option<&impl Serialize>,
) -> Result<(), String> {
    exchange_response(client, token, method, url, None, body)
        .await
        .map(|_| ())
}

async fn exchange_response(
    client: &Client,
    token: &str,
    method: Method,
    url: Url,
    revision: Option<&str>,
    body: Option<&impl Serialize>,
) -> Result<reqwest::Response, String> {
    let mut request = client.request(method, url).bearer_auth(token);
    if let Some(revision) = revision {
        request = request.header("if-match", format!("\"{revision}\""));
    }
    if let Some(body) = body {
        request = request.json(body);
    }
    let response = request
        .send()
        .await
        .map_err(|error| crate::contact_failure(&error))?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    #[derive(Deserialize)]
    struct Refusal {
        error: Option<String>,
    }
    let reason = response
        .json::<Refusal>()
        .await
        .ok()
        .and_then(|refusal| refusal.error)
        .map_or_else(String::new, |reason| format!(": {}", plain(&reason)));
    Err(format!("Universal Exports returned HTTP {status}{reason}"))
}

/// `items` with control characters replaced, joined with commas.
pub(crate) fn joined(items: &[String]) -> String {
    items
        .iter()
        .map(|item| plain(item))
        .collect::<Vec<_>>()
        .join(",")
}

fn print_policy(
    revision: &str,
    writable: bool,
    managed_by: Option<&str>,
    invalid: Option<&str>,
    roles: &[RoleView],
    rules: &[RuleDef],
    operation: Option<&str>,
) {
    println!("revision\t{}", plain(revision));
    if let Some(operation) = operation {
        println!("operation\t{}", plain(operation));
    }
    if let Some(by) = managed_by {
        println!("managed_by\t{}", plain(by));
    }
    if let Some(reason) = invalid {
        println!("invalid\t{}", plain(reason));
    }
    println!("writable\t{writable}");
    for role in roles {
        let mark = if role.editable {
            ""
        } else {
            " (built in, fixed)"
        };
        println!(
            "role\t{}{}\t{}",
            plain(&role.name),
            mark,
            joined(&role.role.actions)
        );
    }
    for (index, rule) in rules.iter().enumerate() {
        let reach = if rule.propagate {
            ""
        } else {
            " (this scope only)"
        };
        println!(
            "rule {index}\t{}\t{}\t{}{}",
            plain(&rule.subject),
            plain(&rule.scope),
            plain(&rule.role),
            reach
        );
    }
}

fn print_global(view: &AccessView) {
    print_policy(
        &view.revision,
        view.writable,
        view.managed_by.as_deref(),
        view.invalid.as_deref(),
        &view.roles,
        &view.rules,
        None,
    );
    let cap = &view.delegable;
    let note = if cap.default { " (default)" } else { "" };
    println!("delegable\t{}{}", joined(&cap.actions), note);
    let weakened = joined(&cap.weakenings);
    if !weakened.is_empty() {
        println!("delegable weakens\t{weakened}");
    }
    println!("chief stored\t{}", joined(&view.chief.stored));
    println!("chief host\t{}", joined(&view.chief.host));
}

fn print_operation(view: &OperationView, operation: &str) {
    print_policy(
        &view.revision,
        view.writable,
        view.managed_by.as_deref(),
        None,
        &view.roles,
        &view.rules,
        Some(operation),
    );
    for role in &view.inherited {
        println!(
            "inherited\t{}\t{}\t{}",
            plain(&role.role),
            plain(&role.from),
            joined(&role.actions)
        );
    }
    for binding in &view.bindings {
        println!(
            "binding\t{}\t{}\t{}",
            plain(&binding.subject),
            plain(&binding.role),
            plain(&binding.tier)
        );
    }
    for orphan in &view.orphaned {
        println!(
            "orphaned\t{}\t{}",
            plain(&orphan.item),
            plain(&orphan.reason)
        );
    }
}

async fn read_policy<T: serde::de::DeserializeOwned>(
    client: &Client,
    server: &Url,
    token: &str,
    operation: Option<&str>,
) -> Result<T, String> {
    let target = url(server, &policy_path(operation, &[]))?;
    exchange_typed(client, token, Method::GET, target, None, None::<&()>).await
}

/// The revision a change is sent under: the one named, else the one read now.
async fn current_revision(
    client: &Client,
    token: &str,
    target: &Url,
    named: Option<String>,
) -> Result<String, String> {
    match named {
        Some(revision) => Ok(revision),
        None => {
            let view: Changed = exchange_typed(
                client,
                token,
                Method::GET,
                target.clone(),
                None,
                None::<&()>,
            )
            .await?;
            Ok(plain(&view.revision))
        }
    }
}

/// Runs an `access` command.
pub(crate) async fn run_access(
    client: &Client,
    server: &Url,
    token: &str,
    command: AccessCommand,
) -> Result<(), String> {
    match command {
        AccessCommand::Show {
            operation: Some(operation),
        } => {
            let view = read_policy(client, server, token, Some(&operation)).await?;
            print_operation(&view, &operation);
        }
        AccessCommand::Show { operation: None } => {
            let view = read_policy(client, server, token, None).await?;
            print_global(&view);
        }
        AccessCommand::Role { command } => {
            let (operation, name, body, verb) = match command {
                RoleCommand::Set {
                    name,
                    actions,
                    description,
                    operation,
                } => {
                    let body = RoleDef {
                        actions,
                        description,
                    };
                    (operation, name, Some(body), Method::PUT)
                }
                RoleCommand::Remove { name, operation } => (operation, name, None, Method::DELETE),
            };
            let view: Changed = read_policy(client, server, token, operation.as_deref()).await?;
            let revision = plain(&view.revision);
            let path = policy_path(operation.as_deref(), &["roles", &name]);
            let _: Changed = exchange_typed(
                client,
                token,
                verb,
                url(server, &path)?,
                Some(&revision),
                body.as_ref(),
            )
            .await?;
            println!("role {} changed", plain(&name));
        }
        AccessCommand::Rules { command } => match command {
            RulesCommand::Export {
                file,
                operation,
                output,
            } => {
                let format = match output {
                    Some(output) => output.format(),
                    None => ai6::bootstrap::format::Format::for_path(&file)
                        .map_err(|error| error.to_string())?,
                };
                let (revision, entries) = if let Some(operation) = operation {
                    let view: OperationView =
                        read_policy(client, server, token, Some(&operation)).await?;
                    (view.revision, view.rules)
                } else {
                    let view: AccessView = read_policy(client, server, token, None).await?;
                    (view.revision, view.rules)
                };
                let document = RulesFile {
                    revision: plain(&revision),
                    rules: entries
                        .into_iter()
                        .map(|rule| RuleEntry {
                            subject: plain(&rule.subject),
                            scope: plain(&rule.scope),
                            role: plain(&rule.role),
                            propagate: rule.propagate,
                        })
                        .collect(),
                };
                let text = ai6::bootstrap::format::to_string(format, &document)
                    .map_err(|error| error.to_string())?;
                std::fs::write(&file, text)
                    .map_err(|error| format!("{}: {error}", file.display()))?;
                println!(
                    "{} rules written to {}",
                    document.rules.len(),
                    file.display()
                );
            }
            RulesCommand::Import { file, operation } => {
                let source = std::fs::read_to_string(&file)
                    .map_err(|error| format!("{}: {error}", file.display()))?;
                let document: RulesFile = ai6::bootstrap::format::parse(&file, &source)
                    .map_err(|error| error.to_string())
                    .and_then(|value| {
                        ai6::guatiao_serde::adapt::from_value(&value)
                            .map_err(|error| error.to_string())
                    })
                    .map_err(|error| format!("{}: {error}", file.display()))?;
                let path = policy_path(operation.as_deref(), &["rules"]);
                let body = RulesBody {
                    rules: document
                        .rules
                        .iter()
                        .map(|rule| RuleBody {
                            subject: rule.subject.clone(),
                            scope: rule.scope.clone(),
                            role: rule.role.clone(),
                            propagate: rule.propagate,
                        })
                        .collect(),
                };
                let _: Changed = exchange_typed(
                    client,
                    token,
                    Method::PUT,
                    url(server, &path)?,
                    Some(&document.revision),
                    Some(&body),
                )
                .await?;
                println!("{} rules imported", document.rules.len());
            }
        },
        AccessCommand::Delegable {
            command: DelegableCommand::Set { actions },
        } => {
            let view: Changed = read_policy(client, server, token, None).await?;
            let revision = plain(&view.revision);
            let _: Changed = exchange_typed(
                client,
                token,
                Method::PUT,
                url(server, &["access", "delegable"])?,
                Some(&revision),
                Some(&DelegableBody {
                    actions: Some(actions),
                }),
            )
            .await?;
            println!("delegable set");
        }
        AccessCommand::Chief {
            command: ChiefCommand::Set { subjects },
        } => {
            let view: Changed = read_policy(client, server, token, None).await?;
            let revision = plain(&view.revision);
            let _: Changed = exchange_typed(
                client,
                token,
                Method::PUT,
                url(server, &["access", "chief"])?,
                Some(&revision),
                Some(&ChiefBody { chief: subjects }),
            )
            .await?;
            println!("chief list set");
        }
        AccessCommand::SignIn { command } => {
            let path = ["access", "sign-in"];
            let target = url(server, &path)?;
            match command {
                SignInCommand::Show => {
                    let view: SignInPolicyView =
                        exchange_typed(client, token, Method::GET, target, None, None::<&()>)
                            .await?;
                    println!("revision\t{}", plain(&view.revision));
                    println!("writable\t{}", view.writable);
                    println!("in force\t{}", view.in_force);
                    println!("offers nothing\t{}", view.offers_nothing);
                    if let Some(reason) = view.invalid {
                        println!("invalid\t{}", plain(&reason));
                    }
                    if let Some(note) = view.note {
                        println!("note\t{}", plain(&note));
                    }
                    match view.policy {
                        Some(policy) => {
                            let body =
                                serde_json::to_value(policy).map_err(|error| error.to_string())?;
                            println!("policy\t{}", plain(&body.to_string()));
                        }
                        None => println!("policy\t-"),
                    }
                }
                SignInCommand::Set {
                    provider,
                    config,
                    revision,
                } => {
                    let config = config
                        .map(|file| {
                            use ai6::guatiao::Alloc;
                            use ai6::guatiao_serde::{Presentation, ValueSeed};
                            use serde::de::DeserializeSeed;

                            let source = std::fs::read(&file)
                                .map_err(|error| format!("{}: {error}", file.display()))?;
                            let mut decoder = serde_json::Deserializer::from_slice(&source);
                            let value = ValueSeed::with(Alloc::rust(), Presentation::default())
                                .deserialize(&mut decoder)
                                .and_then(|value| decoder.end().map(|()| value))
                                .map_err(|error| format!("{}: {error}", file.display()))?;
                            Ok::<_, String>(value.into())
                        })
                        .transpose()?;
                    let revision = current_revision(client, token, &target, revision).await?;
                    let body = SignInPolicyBody { provider, config };
                    let changed: SignInPolicyChanged = exchange_typed(
                        client,
                        token,
                        Method::PUT,
                        target,
                        Some(&revision),
                        Some(&body),
                    )
                    .await?;
                    println!("sign-in policy set");
                    if changed.offers_nothing {
                        println!("no sign-in is offered");
                    }
                    if let Some(note) = changed.note {
                        println!("{}", plain(&note));
                    }
                }
                SignInCommand::Clear { revision } => {
                    let revision = current_revision(client, token, &target, revision).await?;
                    exchange_response(
                        client,
                        token,
                        Method::DELETE,
                        target,
                        Some(&revision),
                        None::<&()>,
                    )
                    .await?;
                    println!("sign-in policy cleared");
                }
            }
        }
        AccessCommand::Check {
            subject,
            action,
            resource,
        } => {
            let mut target = url(server, &["access", "check"])?;
            target
                .query_pairs_mut()
                .append_pair("subject", &subject)
                .append_pair("action", &action)
                .append_pair("resource", &resource);
            let answer: Checked =
                exchange_typed(client, token, Method::GET, target, None, None::<&()>).await?;
            let allowed = if answer.allowed { "allowed" } else { "denied" };
            let tier = plain(answer.tier.as_deref().unwrap_or("-"));
            let role = plain(answer.role.as_deref().unwrap_or("-"));
            let rule = answer
                .rule_index
                .map_or_else(|| "-".to_owned(), |index| index.to_string());
            println!("{allowed}\ttier {tier}\trule {rule}\trole {role}");
        }
    }
    Ok(())
}

/// Runs an `accounts` command.
pub(crate) async fn run_accounts(
    client: &Client,
    server: &Url,
    token: &str,
    command: Option<AccountsCommand>,
) -> Result<(), String> {
    let account_url = |name: &str, tail: &[&str]| {
        let mut path = vec!["accounts", name];
        path.extend(tail);
        url(server, &path)
    };
    let show_secret = |answer: &AccountChanged| {
        if let Some(secret) = &answer.secret {
            println!("password\t{secret}");
        }
    };
    match command.unwrap_or(AccountsCommand::List) {
        AccountsCommand::List => {
            let answer: Vec<AccountView> = exchange_typed(
                client,
                token,
                Method::GET,
                url(server, &["accounts"])?,
                None,
                None::<&()>,
            )
            .await?;
            println!("NAME\tGROUPS\tDISABLED");
            for account in answer {
                println!(
                    "{}\t{}\t{}",
                    plain(&account.name),
                    joined(&account.groups),
                    account.disabled
                );
            }
        }
        AccountsCommand::Create { name, groups } => {
            let body = AccountBody {
                groups: (!groups.is_empty()).then_some(groups),
                ..AccountBody::default()
            };
            let answer = exchange_typed(
                client,
                token,
                Method::PUT,
                account_url(&name, &[])?,
                None,
                Some(&body),
            )
            .await?;
            println!("account {} created", plain(&name));
            show_secret(&answer);
        }
        AccountsCommand::Disable { name } => {
            set_disabled(client, token, account_url(&name, &[])?, true).await?;
            println!("account {} disabled", plain(&name));
        }
        AccountsCommand::Enable { name } => {
            set_disabled(client, token, account_url(&name, &[])?, false).await?;
            println!("account {} enabled", plain(&name));
        }
        AccountsCommand::Groups { name, groups } => {
            let body = AccountBody {
                groups: Some(groups),
                ..AccountBody::default()
            };
            let _: AccountChanged = exchange_typed(
                client,
                token,
                Method::PUT,
                account_url(&name, &[])?,
                None,
                Some(&body),
            )
            .await?;
            println!("groups of {} set", plain(&name));
        }
        AccountsCommand::ResetPassword { name } => {
            let answer = exchange_typed(
                client,
                token,
                Method::POST,
                account_url(&name, &["secret"])?,
                None,
                None::<&()>,
            )
            .await?;
            show_secret(&answer);
        }
        AccountsCommand::Pins {
            name,
            add,
            remove,
            map_add,
            map_remove,
        } => {
            let changing = ![&add, &remove, &map_add, &map_remove]
                .iter()
                .all(|list| list.is_empty());
            let answer: PinsView = if changing {
                let body = PinsBody {
                    add,
                    remove,
                    match_add: map_entries(&map_add)?,
                    match_remove: map_entries(&map_remove)?,
                };
                exchange_typed(
                    client,
                    token,
                    Method::POST,
                    account_url(&name, &["pins"])?,
                    None,
                    Some(&body),
                )
                .await?
            } else {
                exchange_typed(
                    client,
                    token,
                    Method::GET,
                    account_url(&name, &["pins"])?,
                    None,
                    None::<&()>,
                )
                .await?
            };
            for pin in &answer.pins {
                println!("pin\t{}", plain(pin));
            }
            for entry in &answer.matches {
                println!("map\t{}={}", plain(&entry.field), plain(&entry.value));
            }
            println!("max\t{}", answer.max_pins);
        }
    }
    Ok(())
}

async fn set_disabled(
    client: &Client,
    token: &str,
    url: Url,
    disabled: bool,
) -> Result<(), String> {
    let body = AccountBody {
        disabled: Some(disabled),
        ..AccountBody::default()
    };
    exchange_typed::<AccountChanged>(client, token, Method::PUT, url, None, Some(&body))
        .await
        .map(|_| ())
}
