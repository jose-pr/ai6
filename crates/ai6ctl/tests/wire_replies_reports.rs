//! What `ai6ctl reports` sends and prints, against a stand-in gateway. The fixture in `fixtures/`
//! holds the requests (JSON with sorted keys) and the output of every case; an empty fixture is
//! written on the next run.

mod stand_in;

use stand_in::case;

const CONTENT: &str = r#"{"sight":"content","id":"r1","scope":"operation:G",
  "classification":"secret","handling":null,"compartments":["alpha"],"kind":"finding",
  "severity":"info","state":"open","priority":"routine","deadline":null,"credibility":null,
  "created":1.0,"updated":2.0,"untrusted":true,"title":"Title\u0007","text":"Body\u001b text",
  "summary":"why","topics":["a","b"],"revision":3,"updated_by":"p","exposed":true,
  "proposes":null,"filer":{"type":"person","person":"p"},"source":"person:p","reliability":"B",
  "sub_source":null,"from":null,"links":[],"tearline":null,"assessment":null,"resolution":null}"#;
const TEARLINE: &str = r#"{"sight":"tearline","id":"r2","scope":"operation:G",
  "classification":"secret","handling":"noforn","compartments":[],"kind":"finding",
  "severity":"warning","state":"assessed","priority":null,"deadline":null,"credibility":2,
  "created":1.0,"updated":2.0,"untrusted":false,"text":"released"}"#;
const MARKINGS: &str = r#"{"sight":"markings","id":"r3","scope":"operation:G",
  "classification":"top","handling":null,"compartments":["beta","gamma"]}"#;
const ASSESSED: &str = r#"{"sight":"content","id":"r1","scope":"operation:G",
  "classification":null,"handling":null,"compartments":[],"kind":"finding","severity":"info",
  "state":"assessed","priority":null,"deadline":null,"credibility":null,"created":1.0,
  "updated":2.0,"untrusted":false,"title":"T","text":"x","summary":null,"topics":[],
  "revision":1,"updated_by":null,"exposed":false,"proposes":null,
  "filer":{"type":"person","person":"p"},"source":"person:p","reliability":"F","sub_source":null,
  "from":null,"links":[],"tearline":null,
  "assessment":{"verdict":"mission","by":"p","at":3.0},"resolution":null}"#;
const KNOWLEDGE: &str = r#"{"id":"k1","scope":"operation:G","kind":"memory","state":"standing",
  "title":"Remember","summary":null,"topics":["t"],"text":"text","revision":4,"created":1.0,
  "updated":2.0,"updated_by":"p","filer":{"type":"person","person":"p"},"exposed":false,
  "exposures":[],"compartments":[],"proposes":null,"untrusted":false}"#;
const BRIEF: &str = r#"{"id":"k1","scope":"operation:G","kind":"memory","state":"standing",
  "title":"Remember\u0007","summary":"s","topics":[],"revision":4,"updated":2.0,"exposed":false}"#;

#[tokio::test]
async fn reports_send_and_print_what_the_fixture_records() {
    let listed: &'static str = Box::leak(
        format!(
            r#"{{"reports":[{CONTENT},{TEARLINE},{MARKINGS}],"priorities":["routine"],
  "classifications":["secret"],"handlings":["noforn"]}}"#
        )
        .into_boxed_str(),
    );
    let searched: &'static str =
        Box::leak(format!(r#"{{"reports":[{BRIEF}],"total":1}}"#).into_boxed_str());
    let versions: &'static str =
        Box::leak(format!(r#"{{"versions":[{KNOWLEDGE}]}}"#).into_boxed_str());
    let source: &'static str = Box::leak(
        format!(
            r#"{{"source":"person:p","reliability":"B","rated":0.5,"counted":3,"confirmed":2,
  "rule":{{"min_reports":3,"counts":["mission"],"confirms":["mission"],"bands":[1,2]}},
  "reports":[{CONTENT}]}}"#
        )
        .into_boxed_str(),
    );
    stand_in::check(
        "reports.txt",
        include_str!("fixtures/reports.txt"),
        vec![
            (
                "POST /v1/reports",
                vec![
                    (201, CONTENT),
                    (201, KNOWLEDGE),
                    (400, r#"{"error":"no scope\u0007"}"#),
                ],
            ),
            ("GET /v1/reports", vec![(200, listed), (200, searched)]),
            ("PUT /v1/reports/k1", vec![(200, KNOWLEDGE)]),
            (
                "DELETE /v1/reports/k1",
                vec![(200, r#"{"forgotten":"k1"}"#), (202, KNOWLEDGE)],
            ),
            ("GET /v1/reports/k1/versions", vec![(200, versions)]),
            ("GET /v1/reports/r1", vec![(200, CONTENT)]),
            ("GET /v1/reports/r2", vec![(200, TEARLINE)]),
            ("GET /v1/reports/r3", vec![(200, MARKINGS)]),
            ("PUT /v1/reports/r1/assessment", vec![(200, ASSESSED)]),
            ("POST /v1/reports/r1/reopen", vec![(200, CONTENT)]),
            ("GET /v1/reports/sources/person:p", vec![(200, source)]),
            (
                "GET /v1/reports/clearances",
                vec![(
                    200,
                    r#"{"classifications":["secret"],"clearances":[
  {"subject":"person:p","classification":"secret","by":"m","at":1.0}]}"#,
                )],
            ),
            (
                "PUT /v1/reports/clearances/person:p",
                vec![(
                    200,
                    r#"{"subject":"person:p","classification":"secret","by":"m","at":1.0}"#,
                )],
            ),
            (
                "DELETE /v1/reports/clearances/person:p",
                vec![(200, r#"{"revoked":true}"#), (200, r#"{"revoked":false}"#)],
            ),
            (
                "POST /v1/reports/import",
                vec![(201, r#"{"change":"created","id":"r1","title":"First"}"#)],
            ),
        ],
        vec![
            case(&[
                "reports",
                "file",
                "operation:G",
                "--title",
                "T",
                "--text",
                "body",
            ]),
            case(&[
                "reports",
                "file",
                "operation:G",
                "--title",
                "T",
                "--text",
                "body",
                "--summary",
                "s",
                "--topics",
                "a,b",
                "--kind",
                "finding",
                "--severity",
                "warning",
                "--priority",
                "routine",
                "--deadline",
                "9.5",
                "--classification",
                "secret",
                "--handling",
                "noforn",
                "--compartments",
                "alpha,beta",
                "--tearline",
                "released",
                "--tearline-classification",
                "secret",
                "--link",
                "mission:M-1",
            ]),
            case(&[
                "reports",
                "file",
                "operation:G",
                "--title",
                "T",
                "--text",
                "b",
                "--link",
                "bad",
            ]),
            case(&["reports", "file", "m", "--title", "", "--text", "b"]),
            case(&["reports", "list", "--scope", "operation:G"]),
            case(&["reports", "list", "--words", "remember"]),
            case(&[
                "reports",
                "revise",
                "k1",
                "--revision",
                "3",
                "--title",
                "Remember",
                "--text",
                "text",
                "--summary",
                "s",
                "--topics",
                "t",
            ]),
            case(&["reports", "forget", "k1", "--revision", "4"]),
            case(&["reports", "forget", "k1"]),
            case(&["reports", "versions", "k1"]),
            case(&["reports", "show", "r1"]),
            case(&["reports", "show", "r2"]),
            case(&["reports", "show", "r3"]),
            case(&["reports", "assess", "r1", "mission", "--reason", "go"]),
            case(&[
                "reports",
                "assess",
                "r1",
                "later",
                "--reason",
                "wait",
                "--condition",
                "rain",
                "--wait-seconds",
                "60",
                "--credibility",
                "2",
                "--priority",
                "routine",
                "--likelihood",
                "likely",
                "--confidence",
                "high",
            ]),
            case(&["reports", "reopen", "r1", "--reason", "answered"]),
            case(&["reports", "source", "person:p"]),
            case(&["reports", "clearance", "list"]),
            case(&["reports", "clearance", "grant", "person:p", "secret"]),
            case(&["reports", "clearance", "revoke", "person:p"]),
            case(&["reports", "clearance", "revoke", "person:p"]),
            case(&["reports", "import", "tests/fixtures/report_a.md"]),
        ],
    )
    .await;
}
