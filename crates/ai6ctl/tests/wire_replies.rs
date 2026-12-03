//! What `ai6ctl` sends and prints for the review, pairing, secret and sign-in commands, against
//! a stand-in gateway. Each fixture in `fixtures/` holds the requests (JSON with sorted keys) and
//! the output of every case; An empty fixture is written on the next run.

mod stand_in;

use stand_in::{Case, case};

const REVIEWS: &str = r#"[
  {"gate":"output","policy":"standard","pass_at":0.5,"distinct_models":2,"rounds":2,"redo_limit":1,
   "status":"person","why":"two models needed\u0007","iteration":2,"round":1,"sent_back":1,
   "panel":[{"seat":0,"agent":"003","weight":2,"veto":true,"model":"claude"},
            {"seat":1,"agent":"004","role":"reviewer","weight":1,"veto":false,"model":"codex"}],
   "votes":[{"iteration":1,"round":1,"agent":"003","model":"claude","weight":2,"vote":"redo",
             "reasons":["too wide","no\u001b tests"],"at":1.5},
            {"iteration":1,"round":1,"agent":"004","model":"codex","weight":1,"vote":"absent",
             "reasons":[],"at":2.5}],
   "turns":3,"tokens":1200,
   "overrule":{"by":"operator-007","decision":"pass","reason":"fine","at":9.0}},
  {"gate":"plan","policy":"light","pass_at":1.0,"distinct_models":1,"rounds":1,"redo_limit":0,
   "status":"reviewing","why":null,"iteration":1,"round":1,"sent_back":0,
   "panel":[],"votes":[],"turns":0,"tokens":0,"overrule":null}
]"#;

const REVIEW: &str = r#"{"gate":"plan","policy":"light","pass_at":1.0,"distinct_models":1,
  "rounds":1,"redo_limit":0,"status":"passed","why":"operator-007 decided: ok","iteration":1,
  "round":1,"sent_back":0,"panel":[],"votes":[],"turns":0,"tokens":0,
  "overrule":{"by":"operator-007","decision":"pass","reason":"ok","at":3.0}}"#;

#[tokio::test]
async fn reviews_send_and_print_what_the_fixture_records() {
    stand_in::check(
        "reviews.txt",
        include_str!("fixtures/reviews.txt"),
        vec![
            (
                "GET /v1/user/operations/G/missions/G-1/reviews",
                vec![(200, REVIEWS)],
            ),
            (
                "POST /v1/user/operations/G/missions/G-1/reviews/plan/overrule",
                vec![(200, REVIEW)],
            ),
            (
                "POST /v1/user/operations/G/missions/G-1/reviews/output/overrule",
                vec![(400, r#"{"error":"an overrule gives its reason"}"#)],
            ),
        ],
        vec![
            case(&["reviews", "show", "--operation", "G", "G-1"]),
            case(&[
                "reviews",
                "overrule",
                "--operation",
                "G",
                "G-1",
                "--gate",
                "plan",
                "--decision",
                "pass",
                "--reason",
                "ok \"fine\"",
            ]),
            case(&[
                "reviews",
                "overrule",
                "--operation",
                "G",
                "G-1",
                "--decision",
                "redo",
                "--reason",
                "",
            ]),
            case(&[
                "reviews",
                "overrule",
                "--operation",
                "G",
                "G-1",
                "--decision",
                "bogus",
                "--reason",
                "x",
            ]),
        ],
    )
    .await;
}

const INVITATION: &str = r#"{"station_id":"hq","id":"inv-1","link":"ai6-join:abc@host:1","uses":2,
  "valid_for":"30m","expires":99.5}"#;
const SHOWN_PIN: &str = r#"{"station_id":"hq","pin":"123456","expires":10.0,"pin_attempts":3}"#;
const DEVICE: &str = r#"{"station_id":"hq","id":"sha256:aa","source":"203.0.113.9:4000",
  "label":"worker\u0007","expires":20.0}"#;
const LISTENING: &str = r#"{"station_id":"hq","listening":true,"peer_id":"sha256:bb",
  "listen":"0.0.0.0:7000","options":{"invitation":true,"device":false,"pin":true,"pin_attempts":3},
  "pin":{"expires":50.0},"slots":[{"slot":1,"id":"sha256:cc","source":"203.0.113.9:4001","expires":60.0}],
  "peers_weakened":["pin"]}"#;
const SILENT: &str = r#"{"station_id":"hq","listening":false,"peer_id":null,"listen":null,
  "options":{"invitation":true,"device":true,"pin":false,"pin_attempts":3},"pin":null,"slots":[]}"#;

#[tokio::test]
async fn pairing_sends_and_prints_what_the_fixture_records() {
    stand_in::check(
        "pairing.txt",
        include_str!("fixtures/pairing.txt"),
        vec![
            (
                "POST /v1/user/stations/pairing/invite",
                vec![(200, INVITATION)],
            ),
            ("POST /v1/user/stations/pairing/pin", vec![(200, SHOWN_PIN)]),
            ("DELETE /v1/user/stations/pairing/pin", vec![(200, "{}")]),
            (
                "GET /v1/user/stations/pairing",
                vec![(200, LISTENING), (200, SILENT), (200, r#"{"nonsense":1}"#)],
            ),
            (
                "POST /v1/user/stations/pairing/devices/inspect",
                vec![(200, DEVICE)],
            ),
            (
                "POST /v1/user/stations/pairing/devices/approve",
                vec![(200, DEVICE), (409, r#"{"error":"another joiner waits"}"#)],
            ),
            (
                "POST /v1/user/stations/pairing/devices/deny",
                vec![(200, DEVICE)],
            ),
            (
                "POST /v1/user/stations/pairing/submit",
                vec![(200, r#"{"station_id":"hq","submitted":true}"#)],
            ),
        ],
        vec![
            case(&["stations", "pair", "invite"]),
            case(&[
                "stations",
                "pair",
                "invite",
                "--station",
                "hq",
                "--uses",
                "2",
                "--valid-for",
                "30m",
                "--label",
                "worker 2",
                "--address",
                "host:1",
            ]),
            case(&["stations", "pair", "invite", "--uses", "0"]),
            case(&["stations", "pair", "invite", "--valid-for", "soon"]),
            case(&["stations", "pair", "pin"]),
            case(&["stations", "pair", "pin", "--clear"]),
            case(&["stations", "pair", "pending"]),
            case(&["stations", "pair", "pending"]),
            case(&["stations", "pair", "pending"]),
            case(&["stations", "pair", "pending", "ABCD-1234"]),
            case(&[
                "stations",
                "pair",
                "approve",
                "ABCD-1234",
                "--peer-id",
                "sha256:aa",
            ]),
            case(&[
                "stations",
                "pair",
                "--station",
                "hq",
                "approve",
                "ABCD-1234",
                "--peer-id",
                "sha256:zz",
            ]),
            case(&["stations", "pair", "deny", "ABCD-1234"]),
            Case {
                args: &["stations", "pair", "submit", "--slot", "2"],
                stdin: "654321\n",
                env: &[],
            },
            Case {
                args: &["stations", "pair", "--station", "hq", "submit"],
                stdin: "777\n",
                env: &[],
            },
        ],
    )
    .await;
}

const LISTING: &str = r#"{
  "values":[{"name":"forge","scope":"operation:alpha","revision":4,"key_id":"k1\u0007"}],
  "scopes":[{"scope":"operation:alpha","revision":2,"key_id":"k1","stations":["a","b"],"rotating":true},
            {"scope":"global","revision":1,"key_id":"k0","stations":["a"],"rotating":false,
             "refused":"signature"}]}"#;

#[tokio::test]
async fn secrets_send_and_print_what_the_fixture_records() {
    let wait0 = |args: &'static [&'static str], stdin: &'static str| Case {
        args,
        stdin,
        env: &[],
    };
    stand_in::check(
        "secrets.txt",
        include_str!("fixtures/secrets.txt"),
        vec![
            ("GET /v1/user/secrets", vec![(200, LISTING)]),
            (
                "POST /v1/user/secrets/requests",
                vec![(202, r#"{"id":"r1"}"#)],
            ),
            (
                "GET /v1/user/secrets/requests/r1",
                vec![
                    (
                        200,
                        r#"{"state":"done","outcome":{"verb":"put","name":"forge","scope":"global","revision":5,"key_id":"k2","stations":["a","b"],"notes":["wrapped for b\u0007"]}}"#,
                    ),
                    (
                        200,
                        r#"{"state":"pending","unverified":"no certified Station signed"}"#,
                    ),
                    (200, r#"{"state":"pending"}"#),
                    (200, r#"{"state":"failed","error":"there is no value"}"#),
                    (200, r#"{"state":"surprise"}"#),
                    (
                        200,
                        r#"{"state":"done","outcome":{"verb":"rotate-key","scope":"global","key_id":"k3","stations":[],"notes":[]}}"#,
                    ),
                ],
            ),
        ],
        vec![
            case(&["secret", "list"]),
            wait0(
                &[
                    "secret", "put", "forge", "--scope", "global", "--operation", "alpha",
                    "--stations", "a,b", "--pin", "a=sha256:00", "--pin", "b=sha256:11",
                    "--expect", "3", "--wait", "0",
                ],
                "s3cret\n",
            ),
            wait0(&["secret", "put", "bare", "--wait", "0"], "v\r\n"),
            wait0(&["secret", "put", "bare", "--wait", "0"], ""),
            wait0(
                &["secret", "put", "bare", "--pin", "nonsense", "--wait", "0"],
                "v\n",
            ),
            wait0(&["secret", "rotate", "forge", "--expect", "5", "--wait", "0"], "n3w\n"),
            wait0(&["secret", "rotate", "forge", "--wait", "0"], "n3w\n"),
            case(&["secret", "rotate-key", "global", "--wait", "0"]),
            case(&["secret", "grant", "global", "c", "--pin", "sha256:22", "--wait", "0"]),
            case(&["secret", "grant", "global", "c", "--wait", "0"]),
            case(&["secret", "revoke", "global", "c", "--wait", "0"]),
            case(&["secret", "remove", "forge", "--scope", "global", "--wait", "0"]),
            wait0(&["secret", "put", "forge", "--wait", "5"], "s3cret\n"),
            case(&["secret", "status", "r1"]),
            case(&["secret", "status", "r1"]),
            case(&["secret", "status", "r1"]),
            case(&["secret", "status", "r1"]),
            case(&["secret", "status", "r1"]),
        ],
    )
    .await;
}

#[tokio::test]
async fn signing_in_and_factors_send_and_print_what_the_fixture_records() {
    let token = r#"{"token_id":"t1","token":"tok-1","expires_at":100.0,"expires_in":50.0,"ends_at":null,"idle_ends_at":null}"#;
    stand_in::check(
        "sign_in.txt",
        include_str!("fixtures/sign_in.txt"),
        vec![
            (
                "POST /v1/auth/login",
                vec![
                    (201, token),
                    (
                        202,
                        r#"{"pending":"p1","methods":["totp","recovery_code","totp"],"expires_in":300.0}"#,
                    ),
                    (201, token),
                    (202, r#"{"pending":"p2","methods":["totp"],"expires_in":300.0}"#),
                    (401, r#"{"error":"not accepted\u0007"}"#),
                    (201, r#"{"nothing":true}"#),
                    (202, r#"{"methods":["totp"]}"#),
                ],
            ),
            (
                "GET /v1/user/factors",
                vec![(
                    200,
                    r#"{"configured":true,"enrolled":false,"enrolling":true,"may_enrol":true}"#,
                )],
            ),
            (
                "POST /v1/user/factors/totp",
                vec![(
                    200,
                    r#"{"uri":"otpauth://totp/x?secret=ABC","recovery_codes":["aaaa","bbbb"]}"#,
                )],
            ),
            (
                "POST /v1/user/factors/totp/confirm",
                vec![(200, r#"{"enrolled":true}"#)],
            ),
            ("DELETE /v1/user/access/factors/p-1", vec![(204, "")]),
        ],
        vec![
            Case {
                args: &["login", "--name", "alice"],
                stdin: "",
                env: &[("UNEX_PASSWORD", "pw \"1\"")],
            },
            Case {
                args: &["login", "--name", "alice"],
                stdin: "",
                env: &[("UNEX_PASSWORD", "pw"), ("UNEX_CODE", "123456")],
            },
            Case {
                args: &["login", "--name", "alice", "--recovery"],
                stdin: "",
                env: &[("UNEX_PASSWORD", "pw"), ("UNEX_CODE", "abcd")],
            },
            Case {
                args: &["login", "--name", "alice"],
                stdin: "",
                env: &[("UNEX_PASSWORD", "wrong")],
            },
            Case {
                args: &["login", "--name", "alice"],
                stdin: "",
                env: &[("UNEX_PASSWORD", "pw")],
            },
            Case {
                args: &["login", "--name", "alice"],
                stdin: "",
                env: &[("UNEX_PASSWORD", "pw")],
            },
            case(&["factors", "status"]),
            case(&["factors", "enrol"]),
            case(&["factors", "confirm", "123456"]),
            case(&["factors", "reset", "p-1"]),
        ],
    )
    .await;
}
