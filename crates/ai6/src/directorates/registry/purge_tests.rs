//! The delete cases, written once and run on every Registry backend.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::directorates::m::approvals::ActionScope;
use crate::directorates::m::identity::{MissionId, RunId};
use crate::directorates::m::review::{PanelSeat, ReviewGate, ReviewPolicy};
use crate::directorates::medical::usage::UsageTotals;
use crate::directorates::registry::approvals::ApprovalRequest;
use crate::directorates::registry::contexts::{ContextOwner, ContextSource, RunContext};
use crate::directorates::registry::ledgers::LedgerWrite;
use crate::directorates::registry::limits::{ApprovalLimits, ProposalLimits};
use crate::directorates::registry::mission_ids::MissionEntry;
use crate::directorates::registry::mission_issues::{
    IssueLink, IssueProposal, IssueQuestion, IssueReply, LinkRelation, LinkState, ProposalState,
    ProposedIssue, QuestionState, ReplyState,
};
use crate::directorates::registry::reviews::{MissionReview, ReviewMaterial};
use crate::directorates::registry::runs::{FinalReport, NewRun, RunStatus, RunUpdate};
use crate::directorates::registry::store::{AuditRecord, Brief, DEFAULT_LEASE, MissionProposal};
use crate::directorates::registry::suite::{Store, TestRegistry, backend_tests};
use crate::directorates::registry::timeline::TimelineEvent;

backend_tests!(
    a_settled_mission_goes_with_everything_kept_by_it,
    a_queued_or_working_mission_is_refused,
    a_mission_with_a_live_run_is_refused,
    a_stale_revision_is_refused,
    deleting_a_run_leaves_its_mission,
    a_live_run_is_refused,
    a_deleted_mission_s_handle_is_never_given_again,
    an_unknown_mission_or_run_is_not_found,
    deleting_keeps_what_the_mission_spent,
    a_deleted_mission_is_not_entered_again_by_what_entered_it,
    settled_missions_are_listed_oldest_first_when_kept_long_enough,
    a_mission_with_no_run_settled_when_its_brief_was_made,
);

const NOW: f64 = 1_800_000_000.0;
const TTL: Duration = Duration::from_secs(60);

/// How many kinds of record `kept` leaves for a Mission that `everything_of` finds.
const KINDS: usize = 16;

fn brief(id: &str) -> Brief {
    serde_json::from_value(json!({"title": id, "id": id, "operation": "G"})).unwrap()
}

/// A Mission with two Runs and one record of every kind the Registry keeps by it.
struct Kept {
    uid: String,
    handle: String,
    runs: [String; 2],
}

/// Enters a Mission through a proposal, claims it, and gives it two ended Runs and a record of
/// every kind; `finish` settles its brief.
fn kept(registry: &dyn TestRegistry, tag: &str, finish: bool) -> Kept {
    let proposal = MissionProposal::try_new(
        "G",
        MissionId::try_new("parent").unwrap(),
        "coordinator",
        RunId::try_new("provider").unwrap(),
        tag,
        brief(tag),
        &ProposalLimits::default(),
    )
    .unwrap();
    registry.submit_mission_proposal(&proposal).unwrap();
    let promoted = registry
        .promote_mission_proposal("G", &proposal.id, "gateway")
        .unwrap();
    let (uid, handle) = (promoted.key(), promoted.handle.clone().unwrap());
    registry
        .claim_with_lease(
            Some(&uid),
            "station-a",
            DEFAULT_LEASE,
            crate::LeaseMeta::default(),
        )
        .unwrap()
        .unwrap();
    let runs = [format!("{tag}-run-1"), format!("{tag}-run-2")];
    for (index, run) in runs.iter().enumerate() {
        let opened = registry
            .open_run_at(
                NewRun::builder(run.as_str(), &uid, "station-a")
                    .operation("G")
                    .handle(&handle)
                    .number(index as u32 + 1, None)
                    .build(),
                TTL,
                NOW,
            )
            .unwrap();
        registry
            .write_fenced(
                run,
                "station-a",
                opened.fence,
                NOW,
                None,
                RunUpdate::default().status(RunStatus::Ended),
            )
            .unwrap();
        registry
            .file_final_report(&FinalReport::new(
                run.as_str(),
                &uid,
                "all done",
                NOW,
                crate::bounds::Limit::at(1_000),
            ))
            .unwrap();
        registry
            .file_run_context(&RunContext::new(
                run.as_str(),
                ContextOwner::Mission {
                    operation: "G".into(),
                    mission: uid.clone(),
                },
                "hq",
                "claude",
                "claude-code-jsonl",
                ContextSource::Harness,
                NOW,
                "{\"a\":1}\n",
            ))
            .unwrap();
        registry
            .record_usage(
                Some("G"),
                &uid,
                run,
                &UsageTotals {
                    input: 10,
                    cost_micro_usd: 5,
                    ..UsageTotals::default()
                },
                1_790_000_000,
            )
            .unwrap();
    }
    let lines = ["one".to_owned(), "two".to_owned()];
    registry
        .append_run_ledger(&LedgerWrite::new(&uid, "G", "{}", &lines, 1.0))
        .unwrap();
    registry
        .request_approval(
            &ApprovalRequest::try_new(
                "G",
                MissionId::try_new(uid.as_str()).unwrap(),
                RunId::try_new(runs[0].as_str()).unwrap(),
                "007",
                ActionScope::try_new("release", "tag v1").unwrap(),
                "ready",
                "k1",
                &ApprovalLimits::default(),
            )
            .unwrap()
            .expiring(NOW, Duration::from_secs(3_600)),
        )
        .unwrap();
    registry
        .put_mission_review(&MissionReview::open(
            (uid.as_str(), "G", ReviewGate::Output),
            ("one", &ReviewPolicy::new(vec![PanelSeat::agent("r1")])),
            "007",
            ReviewMaterial::default(),
            1.0,
        ))
        .unwrap()
        .unwrap();
    registry
        .link_issue(&IssueLink {
            operation: "G".to_owned(),
            mission_id: uid.clone(),
            tracker: "github".to_owned(),
            item: "o/r#1".to_owned(),
            url: None,
            relation: LinkRelation::Source,
            state: LinkState::Active,
            linked_by: "m".to_owned(),
            linked_at: 1.0,
            status_comment: None,
            phase: None,
            snapshot: None,
            branch: None,
        })
        .unwrap();
    registry
        .ask_issue_question(&IssueQuestion {
            id: String::new(),
            mission_id: uid.clone(),
            tracker: "github".to_owned(),
            item: "o/r#1".to_owned(),
            entry: "ox-1".to_owned(),
            asked_at: 1.0,
            expires_at: 9.0,
            state: QuestionState::Open,
        })
        .unwrap();
    registry
        .store_issue_reply(&IssueReply {
            id: "c1".to_owned(),
            mission_id: uid.clone(),
            tracker: "github".to_owned(),
            item: "o/r#1".to_owned(),
            author_id: "maint".to_owned(),
            author: "Maint".to_owned(),
            body: "hello".to_owned(),
            created: "t".to_owned(),
            state: ReplyState::Pending,
            operator: false,
        })
        .unwrap();
    registry
        .propose_issues(&IssueProposal {
            id: String::new(),
            operation: "G".to_owned(),
            mission_id: uid.clone(),
            proposer: "agent:007".to_owned(),
            specs: vec![ProposedIssue {
                tracker: "github".to_owned(),
                title: "a".to_owned(),
                ..ProposedIssue::default()
            }],
            exposure: Vec::new(),
            findings: Vec::new(),
            dropped: Vec::new(),
            state: ProposalState::Pending,
            decided_by: None,
            mark_ready: false,
            created: Vec::new(),
            failed: Vec::new(),
            retry_key: None,
            told: false,
            at: 1.0,
        })
        .unwrap();
    if finish {
        let claimed = registry.read_claimed(&uid).unwrap().unwrap();
        assert!(
            registry
                .finish(
                    &claimed,
                    &crate::MissionOutcome::bare(true),
                    true,
                    Some(b"log"),
                    Some("station-a")
                )
                .unwrap()
        );
    }
    Kept { uid, handle, runs }
}

/// The kinds of record the Registry still has for `mission`.
fn everything_of(registry: &dyn TestRegistry, mission: &Kept) -> Vec<&'static str> {
    let uid = mission.uid.as_str();
    let mut found = Vec::new();
    let mut note = |kind: &'static str, there: bool| {
        if there {
            found.push(kind);
        }
    };
    note("brief", registry.filed_brief(uid).unwrap().is_some());
    note(
        "handle",
        registry.resolve_mission(&mission.handle).unwrap().is_some(),
    );
    note("uid", registry.resolve_mission(uid).unwrap().is_some());
    note(
        "runs",
        registry
            .runs()
            .unwrap()
            .iter()
            .any(|run| run.mission_id == uid),
    );
    for run in &mission.runs {
        note("report", registry.final_report(run).unwrap().is_some());
        note("context", registry.run_context(run).unwrap().is_some());
    }
    note("ledger", registry.run_ledger(uid).unwrap().is_some());
    note(
        "usage",
        registry.mission_usage(Some("G"), uid).unwrap().is_some(),
    );
    note(
        "approvals",
        !registry
            .mission_approvals("G", uid, NOW)
            .unwrap()
            .is_empty(),
    );
    note(
        "review",
        registry
            .mission_review(uid, ReviewGate::Output)
            .unwrap()
            .is_some(),
    );
    note("links", !registry.issue_links(uid).unwrap().is_empty());
    note(
        "questions",
        !registry.issue_questions(uid).unwrap().is_empty(),
    );
    note("replies", !registry.issue_replies(uid).unwrap().is_empty());
    note(
        "issue proposals",
        !registry.issue_proposals(Some(uid)).unwrap().is_empty(),
    );
    found
}

fn a_settled_mission_goes_with_everything_kept_by_it(store: &dyn Store) {
    let registry = store.handle();
    let gone = kept(&*registry, "one", true);
    let other = kept(&*registry, "two", true);
    let before = everything_of(&*registry, &gone);
    assert_eq!(before.len(), KINDS, "{before:?}");
    registry
        .record_audit(&AuditRecord {
            id: "audit-1".into(),
            actor: "person:007".into(),
            action: "mission.create".into(),
            operation: "G".into(),
            resource: Some(format!("mission:{}", gone.uid)),
            target: gone.uid.clone(),
            at: 1.0,
        })
        .unwrap();
    registry
        .record_event(&TimelineEvent::new("control", "created", "G", 1.0).mission(gone.uid.clone()))
        .unwrap();

    let removed = registry.delete_mission(&gone.uid, None).unwrap();
    assert_eq!(removed.operation.as_deref(), Some("G"));
    assert_eq!(removed.handle.as_deref(), Some(gone.handle.as_str()));
    let expected = [
        (kinds::BRIEFS, 1),
        (kinds::TOMBSTONES, 1),
        (kinds::RUNS, 2),
        (kinds::FINAL_REPORTS, 2),
        (kinds::CONTEXTS, 2),
        (kinds::LEDGERS, 1),
        (kinds::LEDGER_LINES, 2),
        (kinds::APPROVALS, 1),
        (kinds::REVIEWS, 1),
        (kinds::ISSUE_LINKS, 1),
        (kinds::ISSUE_QUESTIONS, 1),
        (kinds::ISSUE_REPLIES, 1),
        (kinds::ISSUE_PROPOSALS, 1),
    ];
    let counted: Vec<_> = expected
        .iter()
        .map(|(kind, _)| (*kind, removed.count(kind)))
        .collect();
    assert_eq!(counted, expected, "{removed:?}");
    assert_eq!(removed.total(), 17);

    assert_eq!(
        everything_of(&*registry, &gone),
        ["handle", "usage"],
        "its handles stay as the tombstone of what entered it, and its spend stays counted"
    );
    assert!(registry.mission_deleted(&gone.uid).unwrap());
    assert!(!registry.mission_deleted(&other.uid).unwrap());
    assert_eq!(
        everything_of(&*registry, &other).len(),
        KINDS,
        "another Mission keeps all of its records"
    );
    assert_eq!(
        registry.audit_records().unwrap().len(),
        1,
        "the audit log is never deleted"
    );
    assert_eq!(registry.timeline_events("G").unwrap().len(), 1);
    assert!(matches!(
        registry.delete_mission(&gone.uid, None),
        Err(PurgeError::NotFound)
    ));
}

fn a_queued_or_working_mission_is_refused(store: &dyn Store) {
    let registry = store.handle();
    let working = kept(&*registry, "working", false);
    let error = registry.delete_mission(&working.uid, None).unwrap_err();
    assert!(matches!(error, PurgeError::Unsettled(_)), "{error}");
    assert_eq!(everything_of(&*registry, &working).len(), KINDS);

    let queued = registry
        .enter_brief(&brief("queued"), &MissionEntry::person(Some("G")))
        .unwrap();
    assert!(matches!(
        registry.delete_mission(&queued.key(), None),
        Err(PurgeError::Unsettled(_))
    ));
    assert!(registry.filed_brief(&queued.key()).unwrap().is_some());
}

fn a_mission_with_a_live_run_is_refused(store: &dyn Store) {
    let registry = store.handle();
    let mission = kept(&*registry, "live", true);
    registry
        .open_run_at(
            NewRun::builder("live-run-3", &mission.uid, "station-a")
                .number(3, None)
                .build(),
            TTL,
            NOW,
        )
        .unwrap();
    let error = registry.delete_mission(&mission.uid, None).unwrap_err();
    assert!(
        matches!(&error, PurgeError::Unsettled(reason) if reason.contains("live-run-3")),
        "{error}"
    );
    assert!(registry.filed_brief(&mission.uid).unwrap().is_some());
}

fn a_stale_revision_is_refused(store: &dyn Store) {
    let registry = store.handle();
    let mission = kept(&*registry, "stale", true);
    let revision = registry.mission_revision(&mission.uid).unwrap().unwrap();
    let error = registry
        .delete_mission(&mission.uid, Some(revision + 1))
        .unwrap_err();
    assert!(
        matches!(error, PurgeError::Changed { revision: now } if now == revision),
        "{error}"
    );
    assert!(registry.filed_brief(&mission.uid).unwrap().is_some());
    assert!(
        registry
            .delete_mission(&mission.uid, Some(revision))
            .is_ok()
    );
    assert_eq!(registry.mission_revision(&mission.uid).unwrap(), None);
}

fn deleting_a_run_leaves_its_mission(store: &dyn Store) {
    let registry = store.handle();
    let mission = kept(&*registry, "runs", true);
    let run = &mission.runs[0];
    let revision = registry.run_revision(run).unwrap().unwrap();
    assert!(matches!(
        registry.delete_run(run, Some(revision + 1)),
        Err(PurgeError::Changed { .. })
    ));
    let removed = registry.delete_run(run, Some(revision)).unwrap();
    assert_eq!(
        removed.counts,
        BTreeMap::from([
            (kinds::RUNS.to_owned(), 1),
            (kinds::FINAL_REPORTS.to_owned(), 1),
            (kinds::CONTEXTS.to_owned(), 1),
            (kinds::USAGE.to_owned(), 1),
        ])
    );
    assert!(registry.run(run).unwrap().is_none());
    assert!(registry.final_report(run).unwrap().is_none());
    assert!(registry.run_context(run).unwrap().is_none());
    let usage = registry
        .mission_usage(Some("G"), &mission.uid)
        .unwrap()
        .unwrap();
    assert_eq!(usage.runs.keys().collect::<Vec<_>>(), [&mission.runs[1]]);
    assert_eq!(usage.total.input, 10);
    assert!(registry.filed_brief(&mission.uid).unwrap().is_some());
    assert!(registry.run(&mission.runs[1]).unwrap().is_some());
    assert!(registry.run_ledger(&mission.uid).unwrap().is_some());
    assert!(matches!(
        registry.delete_run(run, None),
        Err(PurgeError::NotFound)
    ));
}

fn a_live_run_is_refused(store: &dyn Store) {
    let registry = store.handle();
    registry
        .open_run_at(NewRun::new("r-live", "m-1", "station-a"), TTL, NOW)
        .unwrap();
    assert!(matches!(
        registry.delete_run("r-live", None),
        Err(PurgeError::Unsettled(_))
    ));
    assert!(registry.run("r-live").unwrap().is_some());
}

fn a_deleted_mission_s_handle_is_never_given_again(store: &dyn Store) {
    let registry = store.handle();
    let first = kept(&*registry, "first", true);
    assert_eq!(first.handle, "G-1");
    registry.delete_mission(&first.uid, None).unwrap();
    let next = registry
        .enter_brief(&brief("next"), &MissionEntry::person(Some("G")))
        .unwrap();
    assert_eq!(next.handle.as_deref(), Some("G-2"));
}

fn an_unknown_mission_or_run_is_not_found(store: &dyn Store) {
    let registry = store.handle();
    assert!(matches!(
        registry.delete_mission("nothing", None),
        Err(PurgeError::NotFound)
    ));
    assert!(matches!(
        registry.delete_run("nothing", None),
        Err(PurgeError::NotFound)
    ));
    assert!(matches!(
        registry.delete_mission("../escape", None),
        Err(PurgeError::Io(_))
    ));
}

fn deleting_keeps_what_the_mission_spent(store: &dyn Store) {
    let registry = store.handle();
    let mission = kept(&*registry, "spent", true);
    let day = 1_790_000_000;
    let before = registry.operation_cost_on_day(Some("G"), day).unwrap();
    assert_eq!(before, 10, "two Runs spent 5 each");
    registry.delete_mission(&mission.uid, None).unwrap();
    assert_eq!(
        registry.operation_cost_on_day(Some("G"), day).unwrap(),
        before,
        "deleting a Mission does not make room under the Operation's budget"
    );
    // A Run's cost stays on its day too, though its share leaves the Mission's totals.
    let other = kept(&*registry, "spent-too", true);
    let total = registry.operation_cost_on_day(Some("G"), day).unwrap();
    registry.delete_run(&other.runs[0], None).unwrap();
    assert_eq!(
        registry.operation_cost_on_day(Some("G"), day).unwrap(),
        total
    );
}

fn a_deleted_mission_is_not_entered_again_by_what_entered_it(store: &dyn Store) {
    use crate::directorates::registry::sources::{Ingest, SourceItem};
    let registry = store.handle();
    let item = SourceItem {
        id: "o/r#1".to_owned(),
        title: "Fix".to_owned(),
        body: "It broke.".to_owned(),
        url: None,
        labels: Vec::new(),
        author: None,
        updated: "2026-11-02T00:00:00Z".to_owned(),
        code: None,
        code_tag: None,
        event: None,
    };
    assert_eq!(
        registry
            .ingest_source_item("G", "github", &item, "hq")
            .unwrap(),
        Ingest::Queued
    );
    let uid = registry
        .entered_mission_id(&crate::directorates::registry::sources::source_entry(
            "G", "github", &item,
        ))
        .unwrap()
        .expect("the item has a Mission");
    registry
        .claim_with_lease(
            Some(&uid),
            "station-a",
            DEFAULT_LEASE,
            crate::LeaseMeta::default(),
        )
        .unwrap()
        .unwrap();
    let claimed = registry.read_claimed(&uid).unwrap().unwrap();
    registry
        .finish(
            &claimed,
            &crate::MissionOutcome::bare(false),
            false,
            None,
            Some("station-a"),
        )
        .unwrap();
    registry.delete_mission(&uid, None).unwrap();
    assert!(registry.filed_brief(&uid).unwrap().is_none());

    // Polling the same item again creates no Mission.
    assert_eq!(
        registry
            .ingest_source_item("G", "github", &item, "hq")
            .unwrap(),
        Ingest::Finished
    );
    assert!(registry.filed_brief(&uid).unwrap().is_none());
    assert!(registry.list_new().unwrap().is_empty());

    // Nor do a Sleeper window or a review, which enter through the same entry.
    let sleeper = MissionEntry::sleeper("G", "nightly", "20261201T0300Z");
    let first = registry.enter_brief(&brief("window"), &sleeper).unwrap();
    let key = first.key();
    registry
        .claim_with_lease(
            Some(&key),
            "station-a",
            DEFAULT_LEASE,
            crate::LeaseMeta::default(),
        )
        .unwrap()
        .unwrap();
    let claimed = registry.read_claimed(&key).unwrap().unwrap();
    registry
        .finish(
            &claimed,
            &crate::MissionOutcome::bare(true),
            true,
            None,
            Some("station-a"),
        )
        .unwrap();
    registry.delete_mission(&key, None).unwrap();
    let again = registry
        .enter_brief(&brief("window"), &sleeper)
        .unwrap_err();
    assert_eq!(again.kind(), std::io::ErrorKind::AlreadyExists, "{again}");
    assert!(registry.filed_brief(&key).unwrap().is_none());
}

/// Enters a Mission for Operation `operation`, claims it, gives it one Run that ended (or is
/// still live) at `at`, and settles its brief as `state` (`None` leaves it working).
fn settled_at(
    registry: &dyn TestRegistry,
    (operation, tag): (&str, &str),
    at: f64,
    state: Option<&str>,
    live: bool,
) -> String {
    let mut filed = brief(tag);
    filed.operation = Some(operation.to_owned());
    let uid = registry
        .enter_brief(&filed, &MissionEntry::person(Some(operation)))
        .unwrap()
        .key();
    registry
        .claim_with_lease(
            Some(&uid),
            "station-a",
            DEFAULT_LEASE,
            crate::LeaseMeta::default(),
        )
        .unwrap()
        .unwrap();
    let run = format!("{tag}-run");
    let opened = registry
        .open_run_at(
            NewRun::builder(run.as_str(), &uid, "station-a")
                .operation(operation)
                .number(1, None)
                .build(),
            TTL,
            at,
        )
        .unwrap();
    if !live {
        registry
            .write_fenced(
                &run,
                "station-a",
                opened.fence,
                at,
                None,
                RunUpdate::default().status(RunStatus::Ended),
            )
            .unwrap();
    }
    if let Some(state) = state {
        let claimed = registry.read_claimed(&uid).unwrap().unwrap();
        registry
            .finish(
                &claimed,
                &crate::MissionOutcome::bare(state == "done"),
                state == "done",
                None,
                Some("station-a"),
            )
            .unwrap();
    }
    uid
}

fn settled_missions_are_listed_oldest_first_when_kept_long_enough(store: &dyn Store) {
    use crate::bounds::Limit;
    let registry = store.handle();
    let old = settled_at(&*registry, ("G", "old"), NOW - 5_000.0, Some("done"), false);
    let older = settled_at(
        &*registry,
        ("G", "older"),
        NOW - 9_000.0,
        Some("failed"),
        false,
    );
    let recent = settled_at(
        &*registry,
        ("G", "recent"),
        NOW - 100.0,
        Some("done"),
        false,
    );
    let working = settled_at(&*registry, ("G", "working"), NOW - 9_000.0, None, false);
    let live = settled_at(&*registry, ("G", "live"), NOW - 9_000.0, Some("done"), true);
    let elsewhere = settled_at(
        &*registry,
        ("H", "elsewhere"),
        NOW - 9_000.0,
        Some("done"),
        false,
    );
    let cutoff = NOW - 1_000.0;

    let (due, more) = registry
        .settled_before("G", cutoff, Limit::UNBOUNDED)
        .unwrap();
    let ids: Vec<&str> = due.iter().map(|due| due.mission_id.as_str()).collect();
    assert_eq!(ids, [older.as_str(), old.as_str()], "oldest first");
    assert!(!more);
    assert_eq!(due[0].settled_at, NOW - 9_000.0);
    for kept in [&recent, &working, &live, &elsewhere] {
        assert!(!ids.contains(&kept.as_str()), "{kept} is not due");
    }

    let (due, more) = registry.settled_before("G", cutoff, Limit::at(1)).unwrap();
    assert_eq!(
        due.iter()
            .map(|due| due.mission_id.as_str())
            .collect::<Vec<_>>(),
        [older.as_str()]
    );
    assert!(more, "another was due");
    assert!(
        registry
            .settled_before("G", NOW - 20_000.0, Limit::UNBOUNDED)
            .unwrap()
            .0
            .is_empty()
    );
}

fn a_mission_with_no_run_settled_when_its_brief_was_made(store: &dyn Store) {
    use crate::bounds::Limit;
    let registry = store.handle();
    let made = |tag: &str, created: &str| {
        let mut filed = brief(tag);
        filed.created = created.to_owned();
        let uid = registry
            .enter_brief(&filed, &MissionEntry::person(Some("G")))
            .unwrap()
            .key();
        registry
            .claim_with_lease(
                Some(&uid),
                "station-a",
                DEFAULT_LEASE,
                crate::LeaseMeta::default(),
            )
            .unwrap()
            .unwrap();
        let claimed = registry.read_claimed(&uid).unwrap().unwrap();
        registry
            .finish(
                &claimed,
                &crate::MissionOutcome::bare(false),
                false,
                None,
                Some("station-a"),
            )
            .unwrap();
        uid
    };
    let old = made("old", "2020-01-01T00:00:00Z");
    let new = made("new", "2099-01-01T00:00:00Z");
    let undated = made("undated", "");
    let garbled = made("garbled", "last tuesday");
    let (due, _) = registry.settled_before("G", NOW, Limit::UNBOUNDED).unwrap();
    let ids: Vec<&str> = due.iter().map(|due| due.mission_id.as_str()).collect();
    assert_eq!(ids, [old.as_str()], "{new} {undated} {garbled}");
}
