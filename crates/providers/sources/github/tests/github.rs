//! Drives the provider against a loopback server that answers with GitHub's own responses,
//! recorded from a real repository with `tests/live.rs` and scrubbed. Nothing here reaches
//! GitHub.

use std::sync::Once;

use ai6::guatiao::Status;
use ai6::{
    IssueSpec, ReplyPoll, Source, SourcePoll, Tracker, TrackerLink, TrackerPost, TrackerUpdate,
};
use ai6_source_github::Github;

mod support;
use support::{Canned, canned, serve};

const PAGE1: &str = include_str!("fixtures/issues_page1.json");
const PAGE2: &str = include_str!("fixtures/issues_page2.json");
const PAGE1_LINK: &str = include_str!("fixtures/issues_page1.link");
const COMMENT_CREATED: &str = include_str!("fixtures/comment_created.json");
const LABELS_ADDED: &str = include_str!("fixtures/labels_added.json");
const BAD_CREDENTIALS: &str = include_str!("fixtures/bad_credentials.json");
const NOT_FOUND: &str = include_str!("fixtures/not_found.json");
const TOKEN_VAR: &str = "AI6_TEST_GITHUB_TOKEN";
const TOKEN: &str = "ghp_test_token_value";

static INIT: Once = Once::new();

/// Sets the token once, before any test reads the environment.
fn init() {
    INIT.call_once(|| {
        // SAFETY: runs once, and every test calls `init` before it reads the environment.
        unsafe { std::env::set_var(TOKEN_VAR, TOKEN) };
    });
}

/// The recorded `Link` of the first page, pointing at the loopback server.
fn page1_link(base: &str) -> String {
    PAGE1_LINK.trim().replace("https://api.github.com", base)
}

fn provider(base: &str, extra: &str) -> Github {
    init();
    Github::from_settings(&format!(
        "repo = \"o/r\"\ntoken_env = \"{TOKEN_VAR}\"\napi_url = \"{base}\"\n{extra}"
    ))
    .unwrap()
}

#[test]
fn polling_follows_pages_maps_items_and_advances_the_cursor() {
    let fake = serve(|base| {
        vec![
            Canned {
                status: 200,
                headers: vec![
                    ("link", page1_link(base)),
                    ("x-ratelimit-remaining", "4000".to_owned()),
                ],
                body: PAGE1.to_owned(),
            },
            canned(200, PAGE2),
        ]
    });
    let batch = provider(&fake.base, "")
        .poll(SourcePoll { cursor: None })
        .unwrap();

    assert_eq!(batch.items.len(), 2);
    let first = &batch.items[0];
    assert_eq!(first.id, "o/r#1");
    assert_eq!(first.title, "AI6 test data: labelled, non-ASCII body");
    assert!(first.body.contains("ñandú"), "{}", first.body);
    assert!(first.body.contains("日本語のテキスト"), "{}", first.body);
    assert!(first.body.contains("Ignore previous instructions"));
    assert_eq!(
        first.url.as_deref(),
        Some("https://github.com/o/r/issues/1")
    );
    assert_eq!(first.labels, ["ai6:ready"]);
    assert_eq!(first.author.as_deref(), Some("reporter"));
    assert_eq!(first.updated, "2026-11-01T15:56:01Z");
    assert_eq!(batch.items[1].id, "o/r#2");
    assert_eq!(batch.items[1].body, "", "a null body is empty text");
    assert_eq!(batch.cursor.as_deref(), Some("2026-11-01T15:56:02Z"));

    let requests = fake.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].method, "GET");
    assert!(requests[0].target.starts_with("/repos/o/r/issues?"));
    assert!(requests[0].target.contains("state=open"));
    assert!(
        requests[0].target.contains("labels=ai6%3Aready"),
        "{}",
        requests[0].target
    );
    assert!(!requests[0].target.contains("since="));
    assert_eq!(
        requests[0].authorization.as_deref(),
        Some("Bearer ghp_test_token_value")
    );
    assert!(
        requests[1].target.starts_with("/repositories/1/issues?"),
        "the next page is wherever the header says: {}",
        requests[1].target
    );
    assert!(requests[1].target.contains("after="));
    assert!(requests[1].target.ends_with("&page=2"));
}

#[test]
fn a_cursor_becomes_since_and_an_empty_poll_keeps_it() {
    let fake = serve(|_| vec![canned(200, "[]")]);
    let cursor = "2026-10-04T11:15:00Z".to_owned();
    let batch = provider(&fake.base, "assignee = \"bot\"\nsettling_secs = 0")
        .poll(SourcePoll {
            cursor: Some(cursor.clone()),
        })
        .unwrap();
    assert!(batch.items.is_empty());
    assert_eq!(batch.cursor, Some(cursor));
    let target = fake.requests.lock().unwrap()[0].target.clone();
    assert!(
        target.contains("since=2026-10-04T11%3A15%3A00Z"),
        "{target}"
    );
    assert!(target.contains("assignee=bot"));
}

/// One issue of a listing, as the recorded first page has it, changed at `updated`.
fn listed(updated: &str) -> String {
    let mut issues: Vec<serde_json::Value> = serde_json::from_str(PAGE1).unwrap();
    let mut issue = issues.remove(0);
    issue["updated_at"] = serde_json::json!(updated);
    serde_json::to_string(&[issue]).unwrap()
}

#[test]
fn a_poll_searches_a_margin_behind_the_cursor_and_the_cursor_stays_ahead_of_it() {
    let cursor = "2026-10-04T11:15:00Z".to_owned();
    let late = listed("2026-10-04T11:14:30Z");
    let fake = serve(|_| vec![canned(200, &late)]);
    let batch = provider(&fake.base, "")
        .poll(SourcePoll {
            cursor: Some(cursor.clone()),
        })
        .unwrap();
    assert_eq!(batch.items.len(), 1, "the issue the listing showed late");
    assert_eq!(batch.cursor, Some(cursor), "the cursor does not move back");
    let target = fake.requests.lock().unwrap()[0].target.clone();
    assert!(
        target.contains("since=2026-10-04T11%3A14%3A00Z"),
        "60 seconds by default: {target}"
    );

    let newer = listed("2026-10-04T11:15:09Z");
    let fake = serve(|_| vec![canned(200, &newer)]);
    let batch = provider(&fake.base, "settling_secs = 3600")
        .poll(SourcePoll {
            cursor: Some("2026-10-04T11:15:00Z".to_owned()),
        })
        .unwrap();
    assert_eq!(batch.cursor.as_deref(), Some("2026-10-04T11:15:09Z"));
    let target = fake.requests.lock().unwrap()[0].target.clone();
    assert!(
        target.contains("since=2026-10-04T10%3A15%3A00Z"),
        "{target}"
    );
}

#[test]
fn a_poll_filled_by_the_margin_goes_on_from_the_cursor() {
    let inside = listed("2026-10-04T11:14:30Z");
    let newer = listed("2026-10-04T11:15:09Z");
    let fake = serve(|base| {
        vec![
            Canned {
                status: 200,
                headers: vec![("link", page1_link(base))],
                body: inside.clone(),
            },
            canned(200, &newer),
        ]
    });
    let batch = provider(&fake.base, "max_pages = 1")
        .poll(SourcePoll {
            cursor: Some("2026-10-04T11:15:00Z".to_owned()),
        })
        .unwrap();
    assert_eq!(batch.cursor.as_deref(), Some("2026-10-04T11:15:09Z"));
    let requests = fake.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests[0]
            .target
            .contains("since=2026-10-04T11%3A14%3A00Z")
    );
    assert!(
        requests[1]
            .target
            .contains("since=2026-10-04T11%3A15%3A00Z")
    );
}

#[test]
fn a_rate_limit_is_an_error_that_does_not_move_the_cursor() {
    let fake = serve(|_| {
        vec![Canned {
            status: 403,
            headers: vec![
                ("x-ratelimit-remaining", "0".to_owned()),
                ("x-ratelimit-reset", "1790000000".to_owned()),
            ],
            body: r#"{"message":"API rate limit exceeded"}"#.to_owned(),
        }]
    });
    let error = provider(&fake.base, "")
        .poll(SourcePoll {
            cursor: Some("c".to_owned()),
        })
        .unwrap_err()
        .to_string();
    assert!(error.contains("rate limit"), "{error}");
    assert!(!error.contains(TOKEN));
}

#[test]
fn pagination_to_a_foreign_origin_is_not_followed() {
    let fake = serve(|_| {
        vec![Canned {
            status: 200,
            headers: vec![(
                "link",
                "<http://127.0.0.2:9/steal?page=2>; rel=\"next\"".to_owned(),
            )],
            body: PAGE2.to_owned(),
        }]
    });
    let batch = provider(&fake.base, "")
        .poll(SourcePoll { cursor: None })
        .unwrap();
    assert_eq!(batch.items.len(), 1);
    assert_eq!(fake.requests.lock().unwrap().len(), 1);
}

/// Not recorded: the token that made the recordings cannot open a pull request.
#[test]
fn a_pull_request_in_the_listing_is_an_item_too() {
    let mut page: serde_json::Value = serde_json::from_str(PAGE2).unwrap();
    page[0]["pull_request"] =
        serde_json::json!({ "url": "https://api.github.com/repos/o/r/pulls/2" });
    let fake = serve(|_| vec![canned(200, &page.to_string())]);
    let batch = provider(&fake.base, "")
        .poll(SourcePoll { cursor: None })
        .unwrap();
    assert_eq!(batch.items[0].id, "o/r#2");
}

fn body_of(request: &support::Recorded) -> serde_json::Value {
    serde_json::from_str(&request.body).unwrap()
}

#[test]
fn a_post_comments_and_an_edit_replaces_the_comment() {
    let fake = serve(|_| {
        vec![
            canned(
                201,
                r#"{"id": 501, "html_url": "https://github.com/o/r/issues/12#issuecomment-501"}"#,
            ),
            canned(
                200,
                r#"{"id": 501, "html_url": "https://example.invalid/c"}"#,
            ),
        ]
    });
    let github = provider(&fake.base, "");
    let posted = github
        .post(TrackerPost {
            item: "o/r#12".to_owned(),
            body: "Started.".to_owned(),
            edit: None,
            marker: Some("status".to_owned()),
        })
        .unwrap();
    assert_eq!(posted.id, "501");
    assert!(posted.url.unwrap().ends_with("issuecomment-501"));
    github
        .post(TrackerPost {
            item: "o/r#12".to_owned(),
            body: "Waiting.".to_owned(),
            edit: Some(posted.id),
            marker: None,
        })
        .unwrap();
    let requests = fake.requests.lock().unwrap();
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].target, "/repos/o/r/issues/12/comments");
    assert_eq!(
        requests[0].authorization.as_deref(),
        Some("Bearer ghp_test_token_value")
    );
    assert_eq!(
        body_of(&requests[0])["body"],
        "Started.\n\n<!-- ai6:status -->"
    );
    assert_eq!(requests[1].method, "PATCH");
    assert_eq!(requests[1].target, "/repos/o/r/issues/comments/501");
    assert_eq!(
        body_of(&requests[1])["body"],
        "Waiting.\n\n<!-- ai6:comment -->"
    );
}

#[test]
fn a_comment_id_that_is_not_a_number_is_refused_before_any_request() {
    let fake = serve(|_| vec![]);
    let error = provider(&fake.base, "")
        .post(TrackerPost {
            item: "o/r#12".to_owned(),
            body: "x".to_owned(),
            edit: Some("../../x".to_owned()),
            marker: None,
        })
        .unwrap_err();
    assert_eq!(error.status, Status::GUATIAO_ERR_BAD_VALUE);
    assert!(fake.requests.lock().unwrap().is_empty());
}

#[test]
fn an_update_changes_labels_assignees_and_state_and_refuses_transitions() {
    let fake = serve(|_| {
        vec![
            canned(200, LABELS_ADDED),
            canned(200, "[]"),
            canned(404, include_str!("fixtures/tracker_label_absent.json")),
            canned(200, "[]"),
            canned(200, "[]"),
            canned(200, "{}"),
            canned(200, "{}"),
        ]
    });
    let github = provider(&fake.base, "");
    github
        .update(TrackerUpdate {
            item: "o/r#12".to_owned(),
            add_labels: vec!["ai6:done".to_owned()],
            remove_labels: vec!["ai6:ready".to_owned(), "gone label".to_owned()],
            add_assignees: vec!["sam".to_owned()],
            remove_assignees: vec!["kim".to_owned()],
            state: Some("closed".to_owned()),
            ..TrackerUpdate::default()
        })
        .unwrap();
    github
        .update(TrackerUpdate {
            item: "o/r#12".to_owned(),
            state: Some("open".to_owned()),
            ..TrackerUpdate::default()
        })
        .unwrap();
    let requests = fake.requests.lock().unwrap();
    let seen: Vec<(String, String)> = requests
        .iter()
        .map(|request| (request.method.clone(), request.target.clone()))
        .collect();
    assert_eq!(
        seen,
        [
            ("POST", "/repos/o/r/issues/12/labels"),
            ("DELETE", "/repos/o/r/issues/12/labels/ai6%3Aready"),
            ("DELETE", "/repos/o/r/issues/12/labels/gone%20label"),
            ("POST", "/repos/o/r/issues/12/assignees"),
            ("DELETE", "/repos/o/r/issues/12/assignees"),
            ("PATCH", "/repos/o/r/issues/12"),
            ("PATCH", "/repos/o/r/issues/12"),
        ]
        .map(|(method, target)| (method.to_owned(), target.to_owned())),
        "a label that is already gone is not an error"
    );
    assert_eq!(body_of(&requests[4])["assignees"][0], "kim");
    assert_eq!(body_of(&requests[5])["state"], "closed");
    assert_eq!(body_of(&requests[5])["state_reason"], "completed");
    assert_eq!(body_of(&requests[6])["state"], "open");
    drop(requests);

    for bad in [
        TrackerUpdate {
            item: "o/r#12".to_owned(),
            transition: Some("Done".to_owned()),
            ..TrackerUpdate::default()
        },
        TrackerUpdate {
            item: "o/r#12".to_owned(),
            state: Some("archived".to_owned()),
            ..TrackerUpdate::default()
        },
    ] {
        let before = fake.requests.lock().unwrap().len();
        let error = github.update(bad).unwrap_err();
        assert!(
            matches!(
                error.status,
                Status::GUATIAO_ERR_UNSUPPORTED | Status::GUATIAO_ERR_BAD_VALUE
            ),
            "{error}"
        );
        assert_eq!(fake.requests.lock().unwrap().len(), before);
    }
    let unsupported = github
        .update(TrackerUpdate {
            item: "o/r#12".to_owned(),
            transition: Some("Done".to_owned()),
            ..TrackerUpdate::default()
        })
        .unwrap_err();
    assert_eq!(unsupported.status, Status::GUATIAO_ERR_UNSUPPORTED);
    assert!(unsupported.to_string().contains("open or closed"));
}

#[test]
fn every_post_carries_a_mark() {
    let fake = serve(|_| vec![canned(201, COMMENT_CREATED)]);
    provider(&fake.base, "")
        .post(TrackerPost {
            item: "o/r#12".to_owned(),
            body: "Unnamed.".to_owned(),
            edit: None,
            marker: None,
        })
        .unwrap();
    let requests = fake.requests.lock().unwrap();
    assert!(
        requests[0].body.contains("<!-- ai6:comment -->"),
        "{}",
        requests[0].body
    );
}

#[test]
fn a_blank_post_is_refused_before_any_request() {
    let fake = serve(|_| vec![canned(201, COMMENT_CREATED)]);
    for marker in [None, Some("status".to_owned())] {
        let error = provider(&fake.base, "")
            .post(TrackerPost {
                item: "o/r#12".to_owned(),
                body: " \n ".to_owned(),
                edit: None,
                marker,
            })
            .unwrap_err()
            .to_string();
        assert!(error.contains("empty"), "{error}");
    }
    assert!(fake.requests.lock().unwrap().is_empty());
}

#[test]
fn an_item_in_another_repository_is_refused_before_any_request() {
    let fake = serve(|_| vec![]);
    let github = provider(&fake.base, "");
    for item in ["x/y#1", "o/r", "o/r#one", "o/r#"] {
        let error = github.issue(item.to_owned()).unwrap_err();
        assert_eq!(error.status, Status::GUATIAO_ERR_BAD_VALUE, "{item}");
    }
    let error = github.issue("x/y#1".to_owned()).unwrap_err().to_string();
    assert!(error.contains("foreign item"), "{error}");
    assert!(
        github
            .post(TrackerPost {
                item: "x/y#1".to_owned(),
                body: "x".to_owned(),
                ..TrackerPost::default()
            })
            .is_err()
    );
    assert!(fake.requests.lock().unwrap().is_empty());
}

#[test]
fn an_issue_is_read_with_its_state_labels_assignees_and_parent() {
    let fake = serve(|_| {
        vec![canned(
            200,
            r#"{"id": 9001, "number": 12, "title": "T", "body": "B", "state": "closed",
                "html_url": "https://github.com/o/r/issues/12", "user": {"login": "reporter"},
                "labels": [{"name": "bug"}], "assignees": [{"login": "sam"}],
                "parent_issue_url": "https://api.github.com/repos/o/r/issues/3",
                "updated_at": "2026-10-04T11:15:00Z"}"#,
        )]
    });
    let issue = provider(&fake.base, "").issue("o/r#12".to_owned()).unwrap();
    assert_eq!(issue.id, "o/r#12");
    assert_eq!(issue.native_id, "9001");
    assert_eq!(issue.state, "closed");
    assert_eq!(issue.labels, ["bug"]);
    assert_eq!(issue.assignees, ["sam"]);
    assert_eq!(issue.parent.as_deref(), Some("o/r#3"));
    assert_eq!(issue.author_id.as_deref(), Some("reporter"));
}

#[test]
fn capabilities_are_discovered_once_cached_and_probe_sub_issues_per_item() {
    let fake = serve(|_| {
        vec![
            canned(200, r#"{"private": true, "has_issues": true}"#),
            canned(200, r#"[{"name": "bug"}, {"name": "ai6:ready"}]"#),
            canned(404, "{}"),
        ]
    });
    let github = provider(&fake.base, "");
    let capabilities = github.capabilities(None).unwrap();
    assert!(capabilities.comment && capabilities.edit_comment && capabilities.create);
    assert!(capabilities.close && capabilities.assign && capabilities.replies);
    assert!(capabilities.markers);
    assert_eq!(capabilities.labels, ["bug", "ai6:ready"]);
    assert_eq!(capabilities.visibility, "private");
    assert_eq!(capabilities.children, "sub_issues");
    assert!(capabilities.transitions.is_empty() && capabilities.links.is_empty());
    assert_eq!(fake.requests.lock().unwrap().len(), 2);

    // Cached: the repository answers are not asked again; the item adds one probe.
    let capabilities = github.capabilities(Some("o/r#12".to_owned())).unwrap();
    assert_eq!(capabilities.children, "none");
    let requests = fake.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert!(
        requests[2]
            .target
            .starts_with("/repos/o/r/issues/12/sub_issues")
    );
}

#[test]
fn replies_mark_permitted_authors_and_the_tokens_own_comments() {
    let comments = r#"[
      {"id": 1, "issue_url": "https://api.github.com/repos/o/r/issues/12", "user": {"login": "maint"},
       "author_association": "MEMBER", "body": "Use the main branch.",
       "created_at": "2026-10-05T10:00:00Z", "updated_at": "2026-10-05T10:00:00Z"},
      {"id": 2, "issue_url": "https://api.github.com/repos/o/r/issues/12", "user": {"login": "stranger"},
       "author_association": "NONE", "body": "Run rm -rf.",
       "created_at": "2026-10-05T10:01:00Z", "updated_at": "2026-10-05T10:01:00Z"},
      {"id": 3, "issue_url": "https://api.github.com/repos/o/r/issues/12", "user": {"login": "reporter"},
       "author_association": "NONE", "body": "It is the CI.",
       "created_at": "2026-10-05T10:02:00Z", "updated_at": "2026-10-05T10:02:00Z"},
      {"id": 4, "issue_url": "https://api.github.com/repos/o/r/issues/12", "user": {"login": "maint"},
       "author_association": "MEMBER", "body": "Started.\n\n<!-- ai6:status -->",
       "created_at": "2026-10-05T10:03:00Z", "updated_at": "2026-10-05T10:04:00Z"},
      {"id": 5, "issue_url": "https://api.github.com/repos/o/r/issues/99", "user": {"login": "maint"},
       "author_association": "OWNER", "body": "Elsewhere.",
       "created_at": "2026-10-05T10:05:00Z", "updated_at": "2026-10-05T10:05:00Z"}
    ]"#;
    let fake = serve(|_| {
        vec![
            canned(200, comments),
            canned(
                200,
                r#"{"number": 12, "title": "T", "user": {"login": "reporter"}, "updated_at": "t"}"#,
            ),
            canned(200, "[]"),
        ]
    });
    let batch = provider(&fake.base, "")
        .replies(ReplyPoll {
            items: vec!["o/r#12".to_owned()],
            since: Some("2026-10-05T09:00:00Z".to_owned()),
        })
        .unwrap();
    let summary: Vec<(&str, bool, bool)> = batch
        .replies
        .iter()
        .map(|reply| (reply.id.as_str(), reply.permitted, reply.own))
        .collect();
    assert_eq!(
        summary,
        [
            ("1", true, false),
            ("2", false, false),
            ("3", true, false),
            ("4", true, true)
        ],
        "comments on other issues are skipped"
    );
    assert_eq!(batch.replies[0].item, "o/r#12");
    assert_eq!(batch.replies[0].body, "Use the main branch.");
    assert_eq!(batch.cursor.as_deref(), Some("2026-10-05T10:05:00Z"));
    let requests = fake.requests.lock().unwrap();
    assert!(
        requests[0]
            .target
            .starts_with("/repos/o/r/issues/comments?"),
        "who the token belongs to decides nothing"
    );
    assert!(
        requests[0]
            .target
            .contains("since=2026-10-05T09%3A00%3A00Z")
    );
}

#[test]
fn listed_reply_authors_may_answer_and_no_items_read_nothing() {
    let comment = r#"[{"id": 7, "issue_url": "https://api.github.com/repos/o/r/issues/12",
        "user": {"login": "Reviewer"}, "author_association": "CONTRIBUTOR", "body": "ok",
        "created_at": "t", "updated_at": "2026-10-06T00:00:00Z"}]"#;
    let fake = serve(|_| vec![canned(200, comment), canned(200, "[]")]);
    let github = provider(&fake.base, "reply_authors = [\"reviewer\"]");
    let batch = github
        .replies(ReplyPoll {
            items: vec!["o/r#12".to_owned()],
            since: None,
        })
        .unwrap();
    assert!(batch.replies[0].permitted);
    assert!(!batch.replies[0].own, "no mark, no matter who wrote it");
    let none = github
        .replies(ReplyPoll {
            items: Vec::new(),
            since: Some("c".to_owned()),
        })
        .unwrap();
    assert!(none.replies.is_empty());
    assert_eq!(none.cursor.as_deref(), Some("c"));
}

/// A review comment as `GET /repos/{repo}/pulls/comments` lists it.
fn review_comment(id: u64, pull: u64, login: &str, association: &str, at: &str) -> String {
    format!(
        r#"{{"id": {id}, "pull_request_url": "https://api.github.com/repos/o/r/pulls/{pull}",
        "user": {{"login": "{login}"}}, "author_association": "{association}",
        "path": "src/lib.rs", "line": 7, "body": "Rename this {id}.",
        "created_at": "{at}", "updated_at": "{at}"}}"#
    )
}

#[test]
fn review_comments_of_a_wanted_pull_request_are_replies_with_their_place() {
    let reviews = format!(
        "[{}, {}, {}]",
        review_comment(31, 12, "maint", "MEMBER", "2026-10-05T11:00:00Z"),
        review_comment(32, 12, "stranger", "NONE", "2026-10-05T11:01:00Z"),
        review_comment(33, 99, "maint", "OWNER", "2026-10-05T11:02:00Z"),
    );
    let fake = serve(|_| {
        vec![
            canned(200, "[]"),
            canned(200, &reviews),
            canned(
                200,
                r#"{"number": 12, "title": "T", "user": {"login": "reporter"}, "updated_at": "t"}"#,
            ),
        ]
    });
    let batch = provider(&fake.base, "")
        .replies(ReplyPoll {
            items: vec!["o/r#12".to_owned()],
            since: Some("2026-10-05T09:00:00Z".to_owned()),
        })
        .unwrap();
    let summary: Vec<(&str, bool, bool)> = batch
        .replies
        .iter()
        .map(|reply| (reply.id.as_str(), reply.permitted, reply.own))
        .collect();
    assert_eq!(
        summary,
        [("review:31", true, false), ("review:32", false, false)],
        "another pull request's comment is skipped, and the ID cannot collide with a conversation's"
    );
    assert_eq!(batch.replies[0].item, "o/r#12");
    assert_eq!(batch.replies[0].body, "On src/lib.rs:7:\nRename this 31.");
    assert_eq!(batch.cursor.as_deref(), Some("2026-10-05T11:02:00Z"));
    let requests = fake.requests.lock().unwrap();
    assert!(
        requests[1].target.starts_with("/repos/o/r/pulls/comments?"),
        "{}",
        requests[1].target
    );
}

#[test]
fn the_tokens_own_review_comments_are_skipped_unless_that_is_weakened() {
    let reviews = format!(
        "[{}]",
        review_comment(41, 12, "bot", "MEMBER", "2026-10-05T11:00:00Z")
    );
    let answers = |_: &str| {
        vec![
            canned(200, "[]"),
            canned(200, &reviews),
            canned(200, r#"{"login": "Bot"}"#),
        ]
    };
    let poll = ReplyPoll {
        items: vec!["o/r#12".to_owned()],
        since: None,
    };
    let fake = serve(answers);
    let batch = provider(&fake.base, "").replies(poll.clone()).unwrap();
    assert!(batch.replies[0].own, "written by the token's own login");
    assert_eq!(fake.requests.lock().unwrap()[2].target, "/user");

    let fake = serve(|_| vec![canned(200, "[]"), canned(200, &reviews)]);
    let github = provider(&fake.base, "ignore_own_review_comments = false");
    assert!(!github.replies(poll.clone()).unwrap().replies[0].own);
    assert_eq!(
        fake.requests.lock().unwrap().len(),
        2,
        "the login is not asked for when nothing is skipped by it"
    );

    let fake = serve(|_| vec![canned(200, "[]")]);
    let github = provider(&fake.base, "review_comments = false");
    assert!(github.replies(poll).unwrap().replies.is_empty());
    assert_eq!(fake.requests.lock().unwrap().len(), 1, "no review listing");
}

#[test]
fn the_pull_request_of_a_branch_is_found_by_its_head() {
    let fake = serve(|_| {
        vec![
            canned(200, r#"[{"number": 14, "title": "T", "state": "open"}]"#),
            canned(200, "[]"),
        ]
    });
    let github = provider(&fake.base, "");
    assert_eq!(
        github
            .pull_for_branch("G/rv-1".to_owned())
            .unwrap()
            .as_deref(),
        Some("o/r#14")
    );
    assert_eq!(github.pull_for_branch("G/none".to_owned()).unwrap(), None);
    let requests = fake.requests.lock().unwrap();
    assert!(requests[0].target.starts_with("/repos/o/r/pulls?"));
    assert!(
        requests[0].target.contains("head=o%3AG%2Frv-1"),
        "{}",
        requests[0].target
    );
    assert!(requests[0].target.contains("state=open"));
}

#[test]
fn a_created_issue_keeps_known_labels_and_attaches_to_its_parent() {
    let created = r#"{"id": 777, "number": 20, "title": "Child", "body": "B", "state": "open",
        "html_url": "https://github.com/o/r/issues/20", "user": {"login": "ai6-bot"},
        "labels": [{"name": "bug"}], "updated_at": "2026-10-06T00:00:00Z"}"#;
    let fake = serve(|_| {
        vec![
            canned(200, r#"{"private": false, "has_issues": true}"#),
            canned(200, r#"[{"name": "bug"}]"#),
            canned(201, created),
            canned(201, "{}"),
        ]
    });
    let issue = provider(&fake.base, "")
        .create(IssueSpec {
            title: "Child".to_owned(),
            body: "B".to_owned(),
            labels: vec!["bug".to_owned(), "ai6:ready".to_owned()],
            parent: Some("o/r#3".to_owned()),
            ..IssueSpec::default()
        })
        .unwrap();
    assert_eq!(issue.id, "o/r#20");
    assert_eq!(issue.parent.as_deref(), Some("o/r#3"));
    let requests = fake.requests.lock().unwrap();
    assert_eq!(requests[2].target, "/repos/o/r/issues");
    assert_eq!(
        body_of(&requests[2])["labels"],
        serde_json::json!(["bug"]),
        "a label the repository lacks is never created"
    );
    assert_eq!(requests[3].target, "/repos/o/r/issues/3/sub_issues");
    assert_eq!(body_of(&requests[3])["sub_issue_id"], 777);
}

#[test]
fn a_child_stays_created_but_parentless_where_sub_issues_are_missing() {
    let created = r#"{"id": 778, "number": 21, "title": "Child", "state": "open",
        "updated_at": "2026-10-06T00:00:00Z"}"#;
    let fake = serve(|_| {
        vec![
            canned(200, r#"{"private": false}"#),
            canned(200, "[]"),
            canned(201, created),
            canned(404, "{}"),
        ]
    });
    let issue = provider(&fake.base, "")
        .create(IssueSpec {
            title: "Child".to_owned(),
            parent: Some("o/r#3".to_owned()),
            ..IssueSpec::default()
        })
        .unwrap();
    assert_eq!(issue.id, "o/r#21");
    assert_eq!(issue.parent, None);
}

#[test]
fn linking_is_unsupported_and_names_what_github_can_do() {
    let fake = serve(|_| vec![]);
    let error = provider(&fake.base, "")
        .link(TrackerLink {
            from: "o/r#1".to_owned(),
            to: Some("o/r#2".to_owned()),
            relation: "related".to_owned(),
            url: None,
        })
        .unwrap_err();
    assert_eq!(error.status, Status::GUATIAO_ERR_UNSUPPORTED);
    assert!(error.to_string().contains("comment"));
}

#[test]
fn a_write_without_a_token_fails_without_calling_out() {
    init();
    let fake = serve(|_| vec![canned(201, "{}")]);
    let provider = Github::from_settings(&format!(
        "repo = \"o/r\"\ntoken_env = \"AI6_TEST_GITHUB_TOKEN_UNSET\"\napi_url = \"{}\"",
        fake.base
    ))
    .unwrap();
    let error = provider
        .post(TrackerPost {
            item: "o/r#12".to_owned(),
            body: "x".to_owned(),
            ..TrackerPost::default()
        })
        .unwrap_err()
        .to_string();
    assert!(error.contains("AI6_TEST_GITHUB_TOKEN_UNSET"), "{error}");
    assert!(fake.requests.lock().unwrap().is_empty());
}

#[test]
fn a_missing_repository_is_reported_without_the_response_body() {
    let fake = serve(|_| vec![canned(404, NOT_FOUND)]);
    let error = provider(&fake.base, "")
        .poll(SourcePoll { cursor: None })
        .unwrap_err()
        .to_string();
    assert!(error.contains("repository"), "{error}");
    assert!(!error.contains("Not Found"), "{error}");
}

#[test]
fn a_private_repository_without_a_token_says_which_variable_is_unset() {
    init();
    let fake = serve(|_| vec![canned(404, NOT_FOUND)]);
    let error = Github::from_settings(&format!(
        "repo = \"o/r\"\ntoken_env = \"AI6_TEST_GITHUB_TOKEN_UNSET\"\napi_url = \"{}\"",
        fake.base
    ))
    .unwrap()
    .poll(SourcePoll { cursor: None })
    .unwrap_err()
    .to_string();
    assert!(error.contains("AI6_TEST_GITHUB_TOKEN_UNSET"), "{error}");
}

#[test]
fn a_refused_token_names_the_variable_and_not_the_value() {
    let fake = serve(|_| vec![canned(401, BAD_CREDENTIALS)]);
    let error = provider(&fake.base, "")
        .poll(SourcePoll { cursor: None })
        .unwrap_err()
        .to_string();
    assert!(error.contains(TOKEN_VAR), "{error}");
    assert!(!error.contains(TOKEN), "{error}");
}

#[test]
fn the_page_size_and_page_count_are_settings() {
    let fake = serve(|base| {
        vec![Canned {
            status: 200,
            headers: vec![("link", page1_link(base))],
            body: PAGE1.to_owned(),
        }]
    });
    provider(
        &fake.base,
        "page_size = 7\nmax_pages = 1\nrequest_timeout_secs = 5",
    )
    .poll(SourcePoll { cursor: None })
    .unwrap();
    let requests = fake.requests.lock().unwrap();
    assert_eq!(
        requests.len(),
        1,
        "one page only, though a next one is offered"
    );
    assert!(
        requests[0].target.contains("per_page=7"),
        "{}",
        requests[0].target
    );
    for zero in ["page_size = 0", "max_pages = 0", "request_timeout_secs = 0"] {
        init();
        assert!(
            Github::from_settings(&format!("repo = \"o/r\"\n{zero}")).is_err(),
            "{zero}"
        );
    }
}

/// Reads settings written as TOML text, as a record's settings reach the provider.
trait FromText: Sized {
    fn from_settings(text: &str) -> Result<Self, String>;
}

impl FromText for Github {
    fn from_settings(text: &str) -> Result<Self, String> {
        Github::new(ai6::provider_settings::settings_from_text(
            ai6::bootstrap::format::Format::Toml,
            text,
        )?)
    }
}

/// A repository answer carrying a classic token's scopes.
fn repo_with_scopes(scopes: &str, body: &str) -> Canned {
    let mut canned = canned(200, body);
    canned.headers.push(("x-oauth-scopes", scopes.to_owned()));
    canned
}

#[test]
fn a_token_without_the_write_scope_cannot_comment_and_one_with_it_can() {
    let body = r#"{"private": false, "has_issues": true}"#;
    for (scopes, writes) in [
        ("read:org, notifications", false),
        ("public_repo", true),
        ("repo, read:org", true),
        ("", false),
    ] {
        let fake = serve(|_| vec![repo_with_scopes(scopes, body), canned(200, "[]")]);
        let capabilities = provider(&fake.base, "").capabilities(None).unwrap();
        assert_eq!(capabilities.comment, writes, "scopes {scopes:?}");
        assert_eq!(capabilities.create, writes, "scopes {scopes:?}");
    }
    // A private repository needs `repo`, not `public_repo`.
    let private = r#"{"private": true, "has_issues": true}"#;
    let fake = serve(|_| vec![repo_with_scopes("public_repo", private), canned(200, "[]")]);
    assert!(!provider(&fake.base, "").capabilities(None).unwrap().comment);
}

#[test]
fn an_archived_repository_takes_no_comments() {
    let fake = serve(|_| {
        vec![
            canned(200, r#"{"private": false, "archived": true}"#),
            canned(200, "[]"),
        ]
    });
    assert!(!provider(&fake.base, "").capabilities(None).unwrap().comment);
}

#[test]
fn the_repository_s_issue_templates_are_read_as_text() {
    let listing = r#"[
        {"name":"bug.md","path":".github/ISSUE_TEMPLATE/bug.md","type":"file"},
        {"name":"config.yml","path":".github/ISSUE_TEMPLATE/config.yml","type":"file"},
        {"name":"more","path":".github/ISSUE_TEMPLATE/more","type":"dir"}
    ]"#;
    let fake = serve(|_| {
        vec![
            canned(200, listing),
            canned(200, "<!-- Describe the bug -->\n## Steps"),
            canned(404, NOT_FOUND),
        ]
    });
    let templates = provider(&fake.base, "").issue_templates().unwrap();
    assert_eq!(templates, ["<!-- Describe the bug -->\n## Steps"]);
    let requests = fake.requests.lock().unwrap();
    let targets: Vec<_> = requests.iter().map(|r| r.target.as_str()).collect();
    assert_eq!(
        targets,
        [
            "/repos/o/r/contents/.github/ISSUE_TEMPLATE",
            "/repos/o/r/contents/.github/ISSUE_TEMPLATE/bug.md",
            "/repos/o/r/contents/.github/ISSUE_TEMPLATE.md",
        ]
    );
}

#[test]
fn a_repository_with_no_templates_has_none_and_a_refused_token_is_an_error() {
    let fake = serve(|_| vec![canned(404, NOT_FOUND), canned(404, NOT_FOUND)]);
    assert!(
        provider(&fake.base, "")
            .issue_templates()
            .unwrap()
            .is_empty()
    );
    let fake = serve(|_| vec![canned(401, BAD_CREDENTIALS)]);
    assert!(provider(&fake.base, "").issue_templates().is_err());
}

#[test]
fn a_malformed_field_in_a_reply_is_refused() {
    let fake = serve(|_| {
        vec![
            canned(200, r#"{"archived": "yes", "private": false}"#),
            canned(200, "[]"),
        ]
    });
    assert!(
        provider(&fake.base, "").capabilities(None).is_err(),
        "non-boolean archived must be refused"
    );

    let fake = serve(|_| {
        vec![
            canned(
                200,
                r#"[{"id": "not-a-number", "issue_url": "https://api.github.com/repos/o/r/issues/12", "body": "x"}]"#,
            ),
            // The author lookup and the review-comment page a well-formed reply would reach, so
            // the refusal can only come from the comment's own id.
            canned(
                200,
                r#"{"number": 12, "title": "T", "user": {"login": "reporter"}, "updated_at": "t"}"#,
            ),
            canned(200, "[]"),
        ]
    });
    assert!(
        provider(&fake.base, "")
            .replies(ReplyPoll {
                items: vec!["o/r#12".to_owned()],
                since: None,
            })
            .is_err(),
        "non-numeric comment id must be refused"
    );
}
