//! What `ai6ctl` sends and prints for the Mission, Agent, pool, green ink, held brief, issue,
//! Sleeper, quarantine, charge and page commands, against a stand-in gateway. Each fixture in
//! `fixtures/` holds the requests (JSON with sorted keys) and the output of every case; an empty
//! fixture is written on the next run.

mod stand_in;

use stand_in::case;

const CREATED: &str =
    r#"{"operation_id":"G","mission_id":"uid-1","handle":"G-1\u0007","state":"queued"}"#;
const WAITING_FOR_ISSUE: &str = r#"{"operation_id":"G","proposal":"ip-9","state":"waiting"}"#;
const RENAMED: &str =
    r#"{"operation_id":"G","mission_id":"uid-1","handle":"fix","previous":"G-1"}"#;
const DECIDED_RUN: &str = r#"{"operation_id":"G","mission_id":"uid-1","number":2,
  "run_id":"run-2","decision":"redispatch","verdict":"confirmed","note":"n","amendment":"a",
  "by":"operator-007","at":5.5}"#;
const GIVEN_VERDICT: &str = r#"{"operation_id":"G","mission_id":"uid-1","number":1,
  "run_id":"run-1","verdict":"disputed","note":"why","by":"operator-007","at":6.5}"#;
const SETTLED: &str =
    r#"{"operation_id":"G","mission_id":"uid-1","station_id":"hq","state":"failed"}"#;
const GRANT: &str = r#"{"agent":"003","clearance":"desk"}"#;

#[tokio::test]
async fn missions_send_and_print_what_the_fixture_records() {
    stand_in::check(
        "missions.txt",
        include_str!("fixtures/missions.txt"),
        vec![
            (
                "POST /v1/user/operations/G/missions",
                vec![
                    (201, CREATED),
                    (201, CREATED),
                    (201, CREATED),
                    (202, WAITING_FOR_ISSUE),
                    (400, r#"{"error":"a title is 1 to 200 characters\u001b"}"#),
                ],
            ),
            (
                "POST /v1/user/operations/G/missions/uid-1/rename",
                vec![(200, RENAMED)],
            ),
            (
                "POST /v1/user/operations/G/missions/uid-1/verify",
                vec![(200, DECIDED_RUN)],
            ),
            (
                "POST /v1/user/operations/G/missions/uid-1/verdict",
                vec![(200, GIVEN_VERDICT)],
            ),
            (
                "POST /v1/user/operations/G/missions/uid-1/settle",
                vec![(200, SETTLED)],
            ),
            (
                "PUT /v1/user/operations/G/agents/003/clearance",
                vec![(200, GRANT)],
            ),
        ],
        vec![
            case(&[
                "missions",
                "create",
                "--operation",
                "G",
                "--title",
                "T",
                "--prompt",
                "P",
            ]),
            case(&[
                "missions",
                "create",
                "--operation",
                "G",
                "--title",
                "T",
                "--prompt",
                "P",
                "--agent",
                "003",
                "--role",
                "reviewer",
                "--tag",
                "a",
                "--tag",
                "b",
                "--station",
                "hq",
                "--deliverable",
                "report",
                "--deliverable",
                "pull-request:main",
                "--handle",
                "mine",
            ]),
            case(&[
                "missions",
                "create",
                "--operation",
                "G",
                "--title",
                "T",
                "--prompt",
                "P",
                "--issue",
                "gh:o/r#1",
            ]),
            case(&[
                "missions",
                "create",
                "--operation",
                "G",
                "--title",
                "T",
                "--prompt",
                "P",
                "--create-issue",
                "gh",
                "--issue-title",
                "Fix",
                "--issue-body",
                "Body",
            ]),
            case(&[
                "missions",
                "create",
                "--operation",
                "G",
                "--title",
                "",
                "--prompt",
                "P",
            ]),
            case(&[
                "missions",
                "create",
                "--operation",
                "G",
                "--title",
                "T",
                "--prompt",
                "P",
                "--issue",
                "nocolon",
            ]),
            case(&["missions", "rename", "uid-1", "fix", "--operation", "G"]),
            case(&[
                "missions",
                "verify",
                "uid-1",
                "redispatch",
                "--reason",
                "r",
                "--amend",
                "a",
                "--operation",
                "G",
            ]),
            case(&[
                "missions",
                "verify",
                "uid-1",
                "done",
                "--reason",
                "r",
                "--operation",
                "G",
            ]),
            case(&[
                "missions",
                "verdict",
                "uid-1",
                "disputed",
                "--note",
                "why",
                "--operation",
                "G",
            ]),
            case(&[
                "missions",
                "verdict",
                "uid-1",
                "confirmed",
                "--operation",
                "G",
            ]),
            case(&[
                "mission",
                "settle",
                "uid-1",
                "--reason",
                "gone dark",
                "--operation",
                "G",
            ]),
            case(&[
                "agents",
                "--operation",
                "G",
                "lower",
                "003",
                "desk",
                "--reason",
                "noisy",
                "--expires-in-secs",
                "60",
            ]),
            case(&[
                "agents",
                "--operation",
                "G",
                "lower",
                "003",
                "desk",
                "--reason",
                "noisy",
            ]),
        ],
    )
    .await;
}

const STEP: &str = r#"{"id":"req-1","mission":"M","agent":"003","scope":{"kind":"push","target":"origin:main"},
  "reason":"push it","expires_at":5.0,"revision":1,"awaiting":"person","question":false,"title":null}"#;
const DECIDED: &str = r#"{"request":{"id":"req-1","mission":"M","agent":"003",
  "scope":{"kind":"push","target":"origin:main"},"reason":"push it","expires_at":5.0},
  "decision":"approved","signer":"operator-007","at":1.0,"expires_at":9.0,"revoked":null}"#;
const CLASS: &str = r#"{"id":"c1","kinds":["push"],"target_pattern":"origin:*","agents":["003"],
  "roles":[],"clearance_min":"field","max_uses":3,"uses":1,"expires_at":4000000000.0,
  "revoked":null}"#;
const HELD_DECISION: &str = r#"{"key":"k1","state":"released"}"#;

#[tokio::test]
async fn operator_decisions_send_and_print_what_the_fixture_records() {
    stand_in::check(
        "decisions.txt",
        include_str!("fixtures/decisions.txt"),
        vec![
            (
                "POST /v1/user/operations/G/green-ink/req-1/approve",
                vec![(200, DECIDED)],
            ),
            (
                "POST /v1/user/operations/G/green-ink/req-1/reject",
                vec![(200, DECIDED)],
            ),
            (
                "POST /v1/user/operations/G/green-ink/req-1/revoke",
                vec![(200, DECIDED)],
            ),
            (
                "POST /v1/user/operations/G/green-ink/req-1/rearm",
                vec![(200, STEP)],
            ),
            (
                "POST /v1/user/operations/G/class-authorizations",
                vec![(200, CLASS)],
            ),
            (
                "POST /v1/user/operations/G/held-briefs/k1/release",
                vec![(200, HELD_DECISION)],
            ),
            (
                "POST /v1/user/operations/G/held-briefs/k1/refuse",
                vec![(200, HELD_DECISION)],
            ),
            (
                "POST /v1/user/operations/G/pools/team/acct/login/stations",
                vec![(202, "{}")],
            ),
        ],
        vec![
            case(&["green-ink", "approve", "req-1", "--operation", "G"]),
            case(&[
                "green-ink",
                "approve",
                "req-1",
                "--operation",
                "G",
                "--expires-in",
                "60",
                "--note",
                "go ahead",
                "--option",
                "allow",
            ]),
            case(&["green-ink", "reject", "req-1", "--operation", "G"]),
            case(&[
                "green-ink",
                "reject",
                "req-1",
                "--operation",
                "G",
                "--reason",
                "no",
            ]),
            case(&["green-ink", "revoke", "req-1", "--operation", "G"]),
            case(&[
                "green-ink",
                "revoke",
                "req-1",
                "--operation",
                "G",
                "--reason",
                "changed",
            ]),
            case(&["green-ink", "rearm", "req-1", "--operation", "G"]),
            case(&[
                "green-ink",
                "rearm",
                "req-1",
                "--operation",
                "G",
                "--expires-in",
                "30",
                "--note",
                "again",
            ]),
            case(&[
                "class-authorizations",
                "grant",
                "G",
                "push",
                "--target",
                "origin:*",
                "--expires-in",
                "60",
            ]),
            case(&[
                "class-authorizations",
                "grant",
                "G",
                "push",
                "proposal",
                "--target",
                "origin:*",
                "--expires-in",
                "60",
                "--agent",
                "003",
                "--role",
                "reviewer",
                "--proposed-role",
                "writer",
                "--clearance-min",
                "desk",
                "--max-uses",
                "3",
            ]),
            case(&["held-briefs", "release", "k1", "--operation", "G"]),
            case(&["held-briefs", "refuse", "k1", "--operation", "G"]),
            case(&[
                "held-briefs",
                "refuse",
                "k1",
                "--operation",
                "G",
                "--reason",
                "off topic",
            ]),
            case(&[
                "pools",
                "--operation",
                "G",
                "add-station",
                "team",
                "acct",
                "hq",
            ]),
        ],
    )
    .await;
}

const WRITTEN: &str = r#"{"issue":"gh-1","proposal":null,"state":"linked"}"#;
const PROPOSAL: &str = r#"{"id":"ip-1","state":"approved","proposer":"003","mission_id":"M",
  "specs":[],"exposure":[],"findings":[],"dropped":[],"decided_by":"operator-007",
  "mark_ready":true,"created":["gh-2"],"failed":[]}"#;

#[tokio::test]
async fn issues_send_and_print_what_the_fixture_records() {
    stand_in::check(
        "issues.txt",
        include_str!("fixtures/issues.txt"),
        vec![
            (
                "POST /v1/user/operations/G/missions/M/issues",
                vec![(200, WRITTEN)],
            ),
            (
                "POST /v1/user/operations/G/missions/M/issues/gh-1/comments",
                vec![(200, WRITTEN)],
            ),
            (
                "POST /v1/user/operations/G/missions/M/issues/gh-1/update",
                vec![(200, WRITTEN)],
            ),
            ("POST /v1/user/operations/G/issues", vec![(200, WRITTEN)]),
            (
                "POST /v1/user/operations/G/issue-proposals/ip-1/approve",
                vec![(200, PROPOSAL)],
            ),
            (
                "POST /v1/user/operations/G/issue-proposals/ip-1/reject",
                vec![(200, PROPOSAL)],
            ),
        ],
        vec![
            case(&[
                "issues",
                "link",
                "gh-1",
                "--mission",
                "M",
                "--operation",
                "G",
            ]),
            case(&[
                "issues",
                "link",
                "gh-1",
                "--mission",
                "M",
                "--operation",
                "G",
                "--relation",
                "child",
            ]),
            case(&[
                "issues",
                "link",
                "gh-1",
                "--mission",
                "M",
                "--operation",
                "G",
                "--relation",
                "bogus",
            ]),
            case(&[
                "issues",
                "comment",
                "gh-1",
                "--mission",
                "M",
                "--operation",
                "G",
                "--body",
                "done \"now\"",
            ]),
            case(&[
                "issues",
                "update",
                "gh-1",
                "--mission",
                "M",
                "--operation",
                "G",
            ]),
            case(&[
                "issues",
                "update",
                "gh-1",
                "--mission",
                "M",
                "--operation",
                "G",
                "--add-label",
                "a",
                "--remove-label",
                "b",
                "--transition",
                "Done",
                "--close",
                "--add-assignee",
                "x",
                "--remove-assignee",
                "y",
            ]),
            case(&["issues", "create", "gh", "--operation", "G", "--title", "T"]),
            case(&[
                "issues",
                "create",
                "gh",
                "--operation",
                "G",
                "--title",
                "T",
                "--body",
                "B",
                "--label",
                "l",
                "--issue-type",
                "bug",
                "--priority",
                "high",
                "--parent",
                "gh:o/r#1",
                "--mission",
                "M",
            ]),
            case(&["issue-proposals", "approve", "ip-1", "--operation", "G"]),
            case(&[
                "issue-proposals",
                "approve",
                "ip-1",
                "--operation",
                "G",
                "--mark-ready",
            ]),
            case(&["issue-proposals", "reject", "ip-1", "--operation", "G"]),
            case(&[
                "issue-proposals",
                "reject",
                "ip-1",
                "--operation",
                "G",
                "--reason",
                "dup",
            ]),
        ],
    )
    .await;
}

const SLEEPERS: &str = r#"{"operation_id":"G","sleepers":[
  {"name":"deps","title":"Update deps","trigger":"schedule","schedule":"0 3 * * *","on":null,
   "agent":"003","role":null,"stations":[],"standing":false,"resume":false,"enabled":true,
   "authorization":"authorized","authorized_by":"operator-007","next_window":1800000000,
   "last":{"window":"20261025T0300Z","fired_at":1700000000,"mission_id":"uid-1","handle":"G-4",
           "state":"done","reason":null},
   "not_fired":null,"run_now_waiting":false},
  {"name":"tidy\u0007","title":"Tidy","trigger":"event","schedule":"","on":"source:gh:push",
   "agent":null,"role":"writer","stations":["hq"],"standing":true,"resume":true,"enabled":false,
   "authorization":"waiting","authorized_by":null,"next_window":null,"last":null,
   "not_fired":"disabled","run_now_waiting":true}]}"#;
const SLEEPER_STATE: &str = r#"{"operation_id":"G","name":"deps","state":"enabled"}"#;
const SLEEPER_FIRED: &str =
    r#"{"operation_id":"G","name":"deps","state":"fired","window":"manual-1"}"#;
const QUARANTINES: &str = r#"[
  {"agent":"007","operation":"G","reason":"loop\u0007","by":"operator-007","at":10.5,
   "missions":["uid-1","uid-2"]},
  {"agent":"008","operation":null,"reason":"all","by":"station:hq","at":11.0,"missions":[]}]"#;
const LIFTED: &str = r#"{"missions":2}"#;
const WAKE: &str = r#"{"scope":"operation:G","state":"requested","control":"c1","held":true}"#;
const CHARGE_VIEW: &str = r#"{"scope":"operation:G","kind":"operation"}"#;

#[tokio::test]
async fn sleepers_quarantines_and_charges_send_and_print_what_the_fixture_records() {
    stand_in::check(
        "sleepers.txt",
        include_str!("fixtures/sleepers.txt"),
        vec![
            ("GET /v1/user/operations/G/sleepers", vec![(200, SLEEPERS)]),
            (
                "POST /v1/user/operations/G/sleepers/deps/authorize",
                vec![(200, SLEEPER_STATE)],
            ),
            (
                "POST /v1/user/operations/G/sleepers/deps/fire",
                vec![(200, SLEEPER_FIRED)],
            ),
            (
                "GET /v1/user/operations/G/quarantine",
                vec![(200, QUARANTINES)],
            ),
            ("GET /v1/user/quarantine", vec![(200, QUARANTINES)]),
            (
                "POST /v1/user/operations/G/quarantine/007/release",
                vec![(200, LIFTED)],
            ),
            ("POST /v1/user/quarantine/007/release", vec![(200, LIFTED)]),
            (
                "POST /v1/user/charges/operation:G/acknowledge",
                vec![(200, CHARGE_VIEW)],
            ),
            ("POST /v1/user/charges/operation:G/wake", vec![(200, WAKE)]),
            (
                "POST /v1/user/charges/operation:G/restart",
                vec![(200, WAKE)],
            ),
        ],
        vec![
            case(&["sleeper", "list", "G"]),
            case(&["sleeper", "authorize", "G", "deps"]),
            case(&["sleeper", "fire", "G", "deps"]),
            case(&["sleeper", "fire", "G", "deps", "--supersede"]),
            case(&["quarantine", "list", "--operation", "G"]),
            case(&["quarantine", "list"]),
            case(&[
                "quarantine",
                "lift",
                "007",
                "--reason",
                "fixed",
                "--operation",
                "G",
            ]),
            case(&["quarantine", "lift", "007", "--reason", "fixed", "--all"]),
            case(&["charge", "acknowledge", "operation:G"]),
            case(&["charge", "wake", "operation:G"]),
            case(&["charge", "restart", "operation:G"]),
        ],
    )
    .await;
}

const PAGES: &str = r#"[
  {"id":"p1","kind":"html","bytes":120,"expires_at":1800000000.0,"title":"Report\u0007","shared_by":null},
  {"id":"p2","kind":"markdown","bytes":8,"expires_at":null,"title":"Notes","shared_by":"alice"}]"#;
const LINK: &str = r#"{"url":"https://pages.example/p1?t=x","expires_at":9.0}"#;
const SHARED: &str = r#"{"id":"p1","shares":["alice","bob\u0007"]}"#;
const SHARED_NOBODY: &str = r#"{"id":"p1","shares":[]}"#;
const PUBLIC: &str = r#"{"id":"p1","public_url":"https://pages.example/p/abc"}"#;
const NOT_PUBLIC: &str = r#"{"id":"p1","public_url":null}"#;

#[tokio::test]
async fn pages_send_and_print_what_the_fixture_records() {
    stand_in::check(
        "pages.txt",
        include_str!("fixtures/pages.txt"),
        vec![
            ("GET /v1/user/pages", vec![(200, PAGES)]),
            ("POST /v1/user/pages/p1/open", vec![(200, LINK)]),
            (
                "POST /v1/user/pages/p1/remember",
                vec![(200, r#"{"id":"p1"}"#)],
            ),
            (
                "PUT /v1/user/pages/p1/shares",
                vec![(200, SHARED), (200, SHARED_NOBODY)],
            ),
            (
                "PUT /v1/user/pages/p1/public",
                vec![(200, PUBLIC), (200, NOT_PUBLIC)],
            ),
            ("DELETE /v1/user/pages/p1", vec![(204, "")]),
            (
                "POST /v1/user/pages/p2/open",
                vec![(404, r#"{"error":"no such page\u0007"}"#)],
            ),
        ],
        vec![
            case(&["pages", "list"]),
            case(&["pages", "open", "p1"]),
            case(&["pages", "open", "p1", "--network", "own"]),
            case(&["pages", "open", "p2"]),
            case(&["pages", "remember", "p1"]),
            case(&["pages", "forget", "p1"]),
            case(&["pages", "share", "p1", "alice", "bob"]),
            case(&["pages", "share", "p1"]),
            case(&["pages", "public", "p1", "on"]),
            case(&["pages", "public", "p1", "off"]),
            case(&["pages", "rm", "p1"]),
        ],
    )
    .await;
}

const SUITE: &str = r#"{"id":"s1","role":"writer","commit":"0123456789abcdef0123456789abcdef01234567",
  "budget":{"turns":5,"tokens":1000,"estimate_micro_usd":10,"seconds":600},
  "cases":[{"id":"c1","title":"Write it","body":"Write ok.","grader":{"file":"out.txt","equals":"ok"}}]}"#;
const QUEUED: &str = r#"{"mission_id":"uid-1","handle":"G-1",
  "trial":{"suite":"s1","case":"c1","role":"writer","route":{"handler":"claude","model":"opus"},
  "commit":"0123456789abcdef0123456789abcdef01234567",
  "budget":{"turns":5,"tokens":1000,"estimate_micro_usd":10,"seconds":600},
  "grader":{"file":"out.txt","equals":"ok"}},"baseline":"suite"}"#;

#[tokio::test]
async fn trials_send_and_print_what_the_fixture_records() {
    let suites = format!("[{SUITE}]");
    let suites: &'static str = Box::leak(suites.into_boxed_str());
    stand_in::check(
        "trials.txt",
        include_str!("fixtures/trials.txt"),
        vec![
            (
                "GET /v1/user/operations/G/trial-suites",
                vec![(200, suites)],
            ),
            (
                "POST /v1/user/operations/G/trial-suites",
                vec![(201, SUITE)],
            ),
            ("POST /v1/user/operations/G/trials", vec![(201, QUEUED)]),
        ],
        vec![
            case(&["trials", "--operation", "G", "suites"]),
            case(&[
                "trials",
                "--operation",
                "G",
                "register",
                "tests/fixtures/trial_suite.json",
            ]),
            case(&[
                "trials",
                "--operation",
                "G",
                "queue",
                "tests/fixtures/trial_queue.json",
            ]),
            case(&[
                "trials",
                "--operation",
                "G",
                "queue",
                "tests/fixtures/nothing.json",
            ]),
            case(&[
                "trials",
                "--operation",
                "G",
                "register",
                "tests/fixtures/trial_suite_extra.json",
            ]),
        ],
    )
    .await;
}

const PROFILE: &str =
    r#"{"operations":[{"operation_id":"G","parent":"root","actions":["mission.read"]}]}"#;
const EFFECTIVE: &str = r#"{"operation_id":"G","lineage":["root","G"],"inherit":true,
  "definition":{"green_ink":{"expires":30,"kinds":["push"]},"label":"x\u0007","path":"/srv/g"},
  "origins":{"green_ink.expires":"root","green_ink.kinds":"G","label":"G","path":"G","gone":"G"},
  "revision":"4"}"#;

#[tokio::test]
async fn the_effective_operation_prints_what_the_fixture_records() {
    stand_in::check(
        "effective.txt",
        include_str!("fixtures/effective.txt"),
        vec![
            ("GET /v1/user/profile", vec![(200, PROFILE)]),
            (
                "GET /v1/user/roster/operation/G/effective",
                vec![(200, EFFECTIVE)],
            ),
        ],
        vec![
            case(&["operations", "show", "G"]),
            case(&["operations", "show", "G", "--effective"]),
        ],
    )
    .await;
}
