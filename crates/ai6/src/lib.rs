// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The AI6 daemon and public contracts.

#![doc = include_str!("../README.md")]
// The `unsafe` modules are Win32: the performance counter read in `station::resources` and the
// owner-only files in `private_file`.
#![cfg_attr(not(windows), forbid(unsafe_code))]
#![cfg_attr(windows, deny(unsafe_code))]

extern crate alloc;

pub mod bootstrap;
pub mod bounds;
#[cfg(test)]
pub(crate) mod golden;
pub mod kinds;
#[cfg(feature = "gate")]
pub(crate) mod mcp_client;
pub mod private_file;
pub mod provider_settings;
pub mod providers;
pub mod settings;
#[cfg(feature = "tls-roots")]
pub mod tls;
pub mod wire;

pub use bounds::{Limit, Rate, Seconds, TimeLimit};
pub use provider_settings::ChosenSettings;
pub mod directorates;
pub mod station;

pub use coqui_acp_api::{
    Bucket, Coverage, DEFAULT_LIMIT_PHRASES, LimitHit, LimitKind, Refill, Source as UsageSource,
    Spend, Status as BucketStatus, Unit, UsageReport, UsageSupport, infer_limit, limit_kind_of,
};
pub use coqui_acp_provider::{AgentEvent, AgentMessage, AgentSession, DENIED_EVENT, LIMIT_EVENT};
pub use directorates::m::access::{
    ACTIONS, AccessPolicy, AccessPolicyError, AccessSet, AccountInfo, AccountPut, Accounts,
    AncestorLimit, Attempt, Authenticator, AuthorizationDecision, AuthorizationRequest, Authorizer,
    CHIEF_ROLE, CONFIG_ACCESS, CONFIG_ACCOUNTS, Claims, Description, Directory, Editor,
    EffectiveAccess, Explanation, KIND_PREFIX, LimitsDef, Lineage, Lookup, NOT_DELEGABLE,
    OPERATION_ACTIONS, OperationAccess, Orphan, Person, PutOutcome, RESERVED_ROLES, Refusal, Role,
    RoleAuthorizer, RoleAuthorizerBuilder, RoleDef, RolePolicy, RolePolicyError, Rule, RuleDef,
    SCOPE_KINDS, STATION_ACTIONS, Subject, TierKind, Verdict, Waiting, access_from_text,
    check_change, check_operation_change, compile, compile_with_operations, default_delegable,
    role_authorizer, seeded_policy, validate_operation_access,
};
pub use directorates::m::access::{
    KEY_ID_ATTRIBUTE, KEY_SCOPES_ATTRIBUTE, KeyNarrowed, KeyScope, KeyScopeError, clear_key,
    is_key_narrowed, key_id, key_permits, narrow_to_key,
};
pub use directorates::m::approvals::{
    ActionScope, BUILTIN_KINDS, DEFAULT_APPROVAL_TTL, DEFAULT_PROTECTED, DEFAULT_REQUEST_TTL,
    GREEN_INK_REASON, GreenInkDefinition, GreenInkPolicy, GreenInkPreset, NO_APPROVAL_REASON,
    Requirement, SAFE_HOUSE_DELETE, StepRule, classify, clearance_at_least,
};
pub use directorates::m::assistant::{
    AssistantDeskLimits, AssistantGatewayLimits, AssistantLimits, AssistantNarrowing,
    AssistantNarrowingBuilder, AssistantOwnAgentLimits, AssistantPageLimits, AssistantSettings,
    AssistantSettingsBuilder, AssistantViewLimits, NetworkPolicy, PageNetwork, RepoKind,
    SharedRepo,
};
pub use directorates::m::charges::{Charge, ChargeDefinition, ChargeScope};
pub use directorates::m::compartments::{
    Compartment, CompartmentAction, CompartmentCover, CompartmentLimits, CompartmentResource,
    CompartmentSettings, Compartments, CompiledCompartments, CoverTarget, FieldPrincipal,
    HeldCompartment, ReadIn, ReadInSubject,
};
#[cfg(any(feature = "sqlite", feature = "postgres"))]
pub use directorates::m::config::SqlProvider;
pub use directorates::m::config::{
    ConfigDefinitions, ConfigLimits, ConfigProvider, ConfigRecord, ConfigRevision, ConfigScope,
    ConfigSnapshot, ConfigStatus, FileProvider, MemoryProvider, ProviderConfig, RefusedRecord,
    RegistryRecord, Settings, SignInPolicyProvider, SignInProvider, StationRuntime, StoredRecord,
    UnexRecord,
};
pub use directorates::m::cover::{Cover, CoverError, Covers};
pub use directorates::m::harness::{
    HarnessPolicy, PROJECT_DIRECTORIES, PROJECT_FILES, ProjectDecision, ProjectManifest,
    ProjectSettings,
};
pub use directorates::m::identity::{
    AccessTokenRecord, AccessTokenRecordBuilder, BrowserKeyPairing, InvalidIdentity, MissionId,
    RunId, SignInFactor,
};
pub use directorates::m::issues::{
    PublishedSource, PublishedSources, SOURCE_FACTS_KEY, SourcePage, published_facts,
    published_source, source_pages,
};
pub use directorates::m::placement::{
    AgentFacts, DEFAULT_MAX_CPU_PERCENT, DEFAULT_MIN_FREE_MEMORY_MB, Degradation, ExecutionMode,
    OperationPolicy, Placement, PlacementChoice, PlacementRejection, PlacementRequest,
    PlacementStrategy, ResourceLimits, Resources, StationFacts, execution_mode, fitness,
    harness_verdict, place,
};
pub use directorates::m::promotion::{
    CLEARANCE_KIND, DEFAULT_00_MAX_FAILURE_RATE, DEFAULT_00_MISSIONS, DEFAULT_00_QUIET_DAYS,
    DEFAULT_FIELD_MISSIONS, DEFAULT_FIELD_QUIET_DAYS, Promotion, PromotionDefinition,
    PromotionPolicy, PromotionStep, PromotionSubject,
};
pub use directorates::m::records::{
    RecordForm, RecordFormError, RecordKey, from_json as read_definition,
    from_written as read_written,
};
pub use directorates::m::retention::{DEFAULT_MAX_PER_PASS, RetentionDefinition, RetentionPolicy};
pub use directorates::m::review::{
    AppliedPolicy, Ballot, BriefAuthority, BriefNaming, DEFAULT_REVIEWER_TIMEOUT_SECS,
    Decision as ReviewDecision, IgnoredNaming, NO_REVIEW, OnNoAgreement, PanelCandidate,
    PanelRefusal, PanelSeat, PolicyLookup, PolicySource, ReviewChoice, ReviewGate, ReviewPolicy,
    ReviewRefusal, Reviewer, Step as ReviewStep, Vote, VoteAnswer, applicable as applicable_review,
    choose_panel, decide as decide_review, models_of, next_step as review_next_step,
    out_of_budget as review_out_of_budget, read_vote,
};
pub use directorates::m::roster::{
    Agent, AgentQuery, AgentRole, AgentRoute, CoverIdentity, DEFAULT_CHECKPOINT_SECS,
    DEFAULT_MAX_OPERATION_DEPTH, DEFAULT_RETIRE_WARNING_DAYS, OnLost, OnRetire, Operation,
    PinProblem, Retirement, Roster, RosterBuilder, RosterError, RosterErrorKind, RosterSettings,
    RouteBalance, RouteRef, Workspace,
};
pub use directorates::m::scorecard::{
    AgentCard, DEFAULT_SMALL_SAMPLE, DEFAULT_WINDOW_DAYS, Judgment, ModelCard, RouteCard, RunRef,
    Scorecard, ScorecardDefinition, ScorecardPolicy, Standing, from_registry as scorecard_from,
    judge,
};
pub use directorates::m::stewardship::{
    HOLD_KIND, PREFER_KIND, Proposal, Step as ProposedStep, StewardshipPolicy, hold_target,
    propose as propose_from_scorecard, roles_left_empty, route_name,
};
pub use directorates::m::theaters::{
    AgentMode, CableReach, DEFAULT_KEEP_FAILED, DEFAULT_KEEP_FAILED_HOURS, Egress, EgressKind,
    EphemeralAccess, LOCAL_THEATER, RunnerSettings, SshAccess, Theater, TheaterAccess,
    TheaterError, TheaterKind, TheaterSummary, Theaters, TransportAccess, is_sha256_pin,
};
pub use directorates::m::unex_limits::{
    ControlLimits, LoginTable, TextLimits, UnexAttachLimits, UnexGatewayLimits, UnexLimits,
    UnexPairingLimits, UnexSearchLimits, UnexSecretPromptLimits, UnexTimelineLimits,
};
pub use directorates::m::vetting::{
    CHIEF_OF_STAFF_ROLE, DEFAULT_MAX_BRIEF_BYTES, DEFAULT_MAX_PER_HOUR,
    DEFAULT_MAX_PER_SOURCE_PER_HOUR, Finding, FindingKind, KnownWork, PROPOSAL_SOURCE,
    REVIEW_SOURCE, ReviewTarget, Vetting, VettingContext, VettingDefinition, VettingPolicy,
    VettingScope, VettingVerdict, content_digest, is_review, is_untrusted, read_review,
    review_brief, review_target, vet, work_title,
};
pub use directorates::medical::exposure::{
    BRIEF_REGISTRY_DROP, BRIEF_SOURCE, DEFAULT_EXPOSING_TOOLS, Exposure, ExposureDefinition,
    ExposureGate, ExposurePolicy, ExposurePreset, REVIEW, Restriction, cable_source, tool_source,
};
pub use directorates::medical::quarantine::{
    DEFAULT_BUDGET_STOPS, DEFAULT_STALLS, DEFAULT_WINDOW_SECS, Incident, IncidentKind,
    QuarantineDefinition, QuarantinePolicy,
};
pub use directorates::medical::usage::{
    Budget, BudgetBreach, BudgetDefinition, BudgetLevel, BudgetPreset, BudgetScope,
    DEFAULT_WARN_AT_PERMILLE, MissionUsage, UsageTotals, UsageTracker, micro_usd, utc_day,
};
pub use directorates::medical::watchdog::{
    DEFAULT_BLOCKED_AFTER, DEFAULT_LINE_HISTORY, DEFAULT_LOOP_MIN_LINES, DEFAULT_STALL_TIMEOUT,
    Watchdog, WatchdogConfig, WatchdogConfigBuilder, WatchdogOverrides,
};
pub use directorates::q::ephemeral::{
    MadeTheater, MadeTheaters, TheaterMaker, TheaterProvider, TheaterRequest,
};
pub use directorates::q::mcp_listing::{
    McpServerInfo, McpTool, McpToolsAnswer, McpToolsRequest, OverlayReport,
};
pub use directorates::q::provision::{
    DEFAULT_INSTALL_TIMEOUT_SECS, ProbeReport, ProvisionSpec, ProvisionStep, RequiredProgram,
    Requirements, StepStatus, Unmet, probe_resources,
};
pub use directorates::q::safehouse::{
    Change, ChangeLog, CheckpointFile, CheckpointSpec, SafeHouseCheckpoint, SafeHouseClone,
    SafeHouseExports, SafeHouseInfo, SafeHouseProvider, SafeHouseReport, SafeHouseRun,
    SafeHouseSpec,
};
pub use directorates::q::terminal::{
    AgentTerminal, DEFAULT_PIPE, DEFAULT_TERMINAL, ExitInfo, HarnessStdio, READ_TIMED_OUT, Spec,
    Terminal, TerminalBridge, TerminalOffer, TerminalRefusal, TerminalRun, choose_terminal,
};
pub use directorates::q::transport::{
    Capabilities, DEFAULT_MAX_OUTPUT, DEFAULT_READ_LIMIT, DirEntry, DirListing, FileData, Forward,
    ForwardHandle, ForwardInfo, ForwardSpec, Output, ReadSpec, RunSpec, Transport, TransportClient,
    WriteSpec, describe, is_unsupported, unsupported,
};
pub use directorates::q::{
    Account, AccountKind, AccountLogin, AccountPool, CLAUDE_LOGIN_FILE, CODEX_LOGIN_FILE,
    CREDENTIAL_VARIABLES, CommandLogin, PoolChoice, PoolStrategy, ProvidedAccount, RouteStanding,
    choose_pools, choose_route, default_provider_of,
};
pub use directorates::q::{
    Loadout, LoadoutCatalog, LoadoutCatalogBuilder, McpServer, QError, QErrorKind, RunEnv,
    SandboxError, SandboxProfile, SandboxRequest, SecretBroker, SecretDefinition, SecretError,
    SecretFields, SecretInstance, SecretKeeper, SecretLease, SecretLeaseRequest, SecretProvider,
    SecretSource, SecretValue,
};
pub use directorates::registry::accounts::{
    AccountCandidate, AccountClaim, AccountClaimRequest, AccountProfile, AccountRef, AccountState,
    LoginRequest, LoginRequestAction, LoginState, QuotaWindow, RenewalLease, UsageRequest,
    choose_account,
};
pub use directorates::registry::agent_links::{
    AgentLinkBind, AgentLinkRecord, AgentLinkStore, CodeBind,
};
pub use directorates::registry::agent_records::{
    AgentOutcome, AgentOutcomeReport, AgentRecord, AgentTally, ModelTenure, NO_OPERATION,
    OperationRecord,
};
pub use directorates::registry::api_keys::{ApiKeyRecord, ApiKeyStore};
pub use directorates::registry::approvals::{
    Amendment, Approval, ApprovalAnswers, ApprovalForm, ApprovalLink, ApprovalOption,
    ApprovalRequest, ApprovalStatus, Awaiting, ClassAuthorization, Decision, EXPIRY_SIGNER,
    QUESTION_KIND, Rearming, Revising, Revision, Revocation, Ruling, ThreadEntry, ThreadKind,
    validate_form_answers, validate_form_schema,
};
pub use directorates::registry::assistant_log::{
    AssistantConversation, AssistantLogEntry, AssistantLogEvent, AssistantTurn,
};
pub use directorates::registry::backend::{
    AccessTokenStore, AccountStore, AgentRecordStore, AgentRoleStore, ApprovalStore,
    AssistantLogStore, AuditStore, BriefStore, CableStore, ClearanceStore, Limited, LogbookStore,
    QuarantineStore, RegistryBackend, RunContextStore, RunStore, SealedStore, SleeperStore,
    SourceStore, StationStore, TimelineStore, UsageStore, VettingStore,
};
pub use directorates::registry::bona_fides::{
    KeepVerified, LibraryPin, Origin, PinCheck, PinSet, PluginProfile, Provenance, PublisherKey,
    Require, SignatureCheck, library_pin, record_digest,
};
pub use directorates::registry::brief_data::{
    BriefData, FollowUp, LeaseMeta, Opaque, OriginEvent, OriginManual, SleeperOrigin, SourceOrigin,
};
pub use directorates::registry::cables::{
    Cable, CableAction, CableAuditRecord, CableConfig, CableDelivery, CableDraft, CableEndpoint,
    CableEndpointBuilder, CableError, CableGrant, CableHeldDelivery, CableHeldRecipient,
    CableInboundMode, CablePolicy, CablePrincipal, CablePrincipalBuilder, CableRecipient,
    CableRelay, CableRelayBuilder, CableRelayError, CableRelease, CableScope, CableSendRequest,
    CableState, CableTarget, MAX_CABLE_FANOUT,
};
pub use directorates::registry::clearance::{ClearanceGrant, GrantReads};
pub use directorates::registry::contexts::{
    ContextOwner, ContextSource, EVENTS_FORMAT as CONTEXT_EVENTS_FORMAT, RunContext,
};
pub use directorates::registry::controls::{ControlRecord, ControlStore};
pub use directorates::registry::holds::{AUTOMATIC as AUTOMATIC_HOLD, HoldStore, RosterHold};
pub use directorates::registry::ledgers::{LedgerContext, LedgerWrite, RunLedger, RunLedgerStore};
pub use directorates::registry::limits::{
    AccountLimits, AgentLimits, AgentLinkLimits, AgentRoleLimits, ApiKeyLimits, ApprovalLimits,
    AssistantLogLimits, AuditLimits, BriefLimits, CableLimits, ClearanceLimits, ContextLimits,
    FileLimits, HeldLimits, HoldLimits, LedgerLimits, LogbookLimits, PrincipalLimits,
    ProposalLimits, QuarantineLimits, RegistryLimits, RunLimits, SleeperLimits, SourceLimits,
    StationLimits, TimelineLimits, TokenLimits, UsageLimits,
};
pub use directorates::registry::logbook::{
    Severity, StationFinding, StationFindingKind, StationReport,
};
pub use directorates::registry::mission_ids::{
    MissionEntry, MissionHandle, is_uid, new_uid, run_handle, valid_handle,
};
pub use directorates::registry::outcome::{
    Ended, Kept, Lost, MissionOutcome, Refused, TrialResult, Withdrawn,
};
pub use directorates::registry::pins::{AccountPins, PinChange, PinMatch, PinStore};
pub use directorates::registry::principals::{PrincipalRecord, PrincipalStore};
pub use directorates::registry::quarantine::Quarantine;
pub use directorates::registry::runs::{
    Evidence, FinalReport, MissionVerdict, NewRun, NewRunBuilder, OutcomeVerdict, ProbeResult,
    PromptRecord, RunError, RunHistory, RunLaunch, RunRecord, RunResult, RunStart, RunStatus,
    RunUpdate,
};
pub use directorates::registry::sleepers::{
    Cron, CronError, EventTrigger, Fire, FireRequest, RunNow, SLEEPER_BRIEF_SOURCE, Sleeper,
    SleeperAuthorization, SleeperEvent, SleeperMark, manual_label, run_sleeper_now, window_label,
    window_of,
};
pub use directorates::registry::sources::{
    FinishedSourceBrief, Ingest, IntakeRoles, SOURCE_BRIEF_PREFIX, Source, SourceBatch,
    SourceFacts, SourceItem, SourcePoll, settled_cursor, source_brief,
};
#[cfg(feature = "postgres")]
#[doc(hidden)]
pub use directorates::registry::sql::PostgresTestSchema;
#[cfg(any(feature = "sqlite", feature = "postgres"))]
pub use directorates::registry::sql::{SqlOptions, SqlOptionsBuilder, SqlRegistry};
pub use directorates::registry::station_links::{StationLinkRecord, StationLinkStore};
pub use directorates::registry::store::{
    AuditRecord, Brief, BriefSearch, DEFAULT_LEASE, FileRegistry, FileRegistryBuilder, FiledBrief,
    HeadquartersLease, Lease, LeaseRecovery, MissionProposal, Reentry, StationRecord,
    StationSettings, StationSettingsBuilder,
};
pub use directorates::registry::timeline::{TimelineDetail, TimelineDetailKey, TimelineEvent};
pub use directorates::registry::tracker::{
    IssueSpec, PostedComment, REVIEW_REPLY_PREFIX, Reply, ReplyBatch, ReplyPoll, SourceBoard,
    SourceRead, SourceReadAnswer, SourceReadComment, SourceReadItem, Tracker, TrackerCapabilities,
    TrackerIssue, TrackerLink, TrackerPost, TrackerUpdate, settings_from_table,
};
pub use directorates::registry::vetting::{Clearance, HeldBrief};
pub use directorates::section_00::agent::{
    AgentHandler, AgentResume, AgentStart, Answer, AssistantMode, AssistantNetwork, ChoiceInfo,
    ConfigInfo, McpServerRef, ModelInfo, OverlaySkill, READ_CLEARANCE, RunHook, RunOverlays,
    RunRecordFile, RunRecordQuery, SessionInfo, SessionList, StartLedger, StartOptions,
    clearance_reads_only, clearance_runs_commands,
};
pub use directorates::section_00::agent::{TokenCapRefusal, is_token_cap_refusal};
pub use directorates::section_00::assistant::{
    ASSISTANT_CABLE_MCP_ENV_PREFIX, ASSISTANT_CABLE_MCP_SERVER, ASSISTANT_CABLE_MCP_TOKEN_ENV,
    ASSISTANT_CABLE_MCP_URL_ENV, ASSISTANT_MCP_ENV_PREFIX, ASSISTANT_MCP_PATH,
    ASSISTANT_MCP_SERVER, ASSISTANT_MCP_TOKEN_ENV, ASSISTANT_MCP_URL_ENV,
    ASSISTANT_PUBLISH_PAGE_TOOL, ASSISTANT_SHARED_CHANGE_TOOL, AssistantCable,
    AssistantCableDecision, AssistantCableGrant, AssistantChange, AssistantCommand,
    AssistantCommit, AssistantEvent, AssistantImage, AssistantJob, AssistantPageFile,
    AssistantReach, AssistantReport, AssistantRun, AssistantSharedBase, AssistantWorkspace,
    EVENT_ACCEPTED, EVENT_CABLE_PROPOSAL, EVENT_CABLE_SENT, EVENT_CLOSED, EVENT_COMMANDS,
    EVENT_COMPLETED, EVENT_FAILED, EVENT_INTERRUPTED, EVENT_LIMIT, EVENT_NOTICE, EVENT_REJECTED,
    EVENT_TEXT, EVENT_TOOL, SCRIPT_ENVIRONMENT, credential_dir_var, host_pattern, interpreter_name,
    page_call_digest,
};
pub use directorates::section_00::content::{MessageContent, MessageImage};
pub use directorates::section_00::loadout::{
    ACCEPT_MCP_DENY, ACCEPT_SANDBOX_NETWORK, ACCEPT_SANDBOX_WRITE, LoadoutMcp, LoadoutSandbox,
    LoadoutSupport, RESERVED_SERVERS, ResolvedSandbox, RunLoadout,
};
pub use directorates::section_00::session_command::{
    CLEARED_EVENT, COMPACT_FAILED_EVENT, COMPACTED_EVENT, SESSION_COMMAND_PREFIX, SessionChange,
    SessionCommand, SessionCommands,
};
pub use guatiao;
pub use guatiao_serde;
pub use station::pairing_wire::{
    PairingAction, PairingAnswer, PairingDevice, PairingInvitation, PairingInviteRequest,
    PairingOptionsSummary, PairingPinSummary, PairingRequest, PairingShownPin, PairingSlotSummary,
    PairingStatus, PairingSubmitRequest, parse_pairing_duration,
};
#[cfg(feature = "daemon")]
pub use station::server::{
    DEFAULT_CONFIG_POLL, DEFAULT_LISTEN, DEFAULT_MAX_CONCURRENT_MISSIONS, DEFAULT_RESOURCES_EVERY,
    ServeConfig, StationConfig, StationConfigBuilder, StationRole, open_existing_sealing_vault,
    open_sealing_vault, serve, serve_with_capacity, serve_with_config_dir,
    serve_with_config_dir_and_capacity, serve_with_options, serve_with_plugins,
    serve_with_plugins_and_capacity,
};
