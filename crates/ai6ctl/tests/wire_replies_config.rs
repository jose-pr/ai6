//! What `ai6ctl` sends and prints for the overlay, MCP server, compartment, ledger, key-revoke,
//! probe and product commands, against a stand-in gateway. Each fixture in `fixtures/` holds the
//! requests (JSON with sorted keys) and the output of every case; an empty fixture is written on
//! the next run.

mod stand_in;

use stand_in::case;

const OVERLAY_RECORDS: &str = r#"{"kind":"overlays","revision":"4","writable":true,"records":[
  {"key":"tools","revision":"r1","definition":{"source":"git+https://example.invalid/t.git@main",
   "pin":"sha256:ab\u0007","secrets":["tok"],"private":true}},
  {"key":"plain","revision":"r2","definition":{"path":"/srv/overlay"}}]}"#;
const OVERLAYS_HELD: &str = r#"{"stations":[
  {"station":"a","overlays":[
    {"name":"tools","digest":"sha256:1","skills":["x","y\u0007"],"has_bin":true,"has_python":false,"at":1.0},
    {"name":"plain","digest":"sha256:2","commit":"abc","skills":[],"has_bin":false,"has_python":true,"at":2.0}]},
  {"station":"b","overlays":[
    {"name":"tools","digest":"sha256:3","skills":["z"],"has_bin":false,"has_python":false,"at":3.0}]}]}"#;
const MCP_RECORDS: &str = r#"{"kind":"mcps","revision":"2","writable":true,"records":[
  {"key":"files","revision":"r1","definition":{"command":["mcp-files","--root","."],"deny":["rm","mv\u001b"]}},
  {"key":"bare","revision":"r2","definition":{"command":["b"]}}]}"#;
const MCP_ANSWER: &str = r#"{"server":"files","station_id":"worker","at":5.5,
  "server_info":{"name":"files","version":"2"},
  "tools":[{"name":"read","description":"Reads\u001b[31m a file\nsecond line","input_schema":{"type":"object","properties":{"path":{"type":"string"}}}},
           {"name":"ping"}],
  "error":"stopped: bad token"}"#;
const MCP_QUIET: &str =
    r#"{"server":"files","station_id":"worker","at":5.5,"tools":[],"error":null}"#;

#[tokio::test]
async fn overlays_and_mcp_send_and_print_what_the_fixture_records() {
    stand_in::check(
        "config_servers.txt",
        include_str!("fixtures/config_servers.txt"),
        vec![
            ("GET /v1/user/roster/overlays", vec![(200, OVERLAY_RECORDS)]),
            ("GET /v1/user/overlays", vec![(200, OVERLAYS_HELD)]),
            ("GET /v1/user/roster/mcps", vec![(200, MCP_RECORDS)]),
            (
                "POST /v1/user/mcp/files/tools",
                vec![(200, MCP_ANSWER), (200, MCP_QUIET)],
            ),
            (
                "POST /v1/user/mcp/gone/tools",
                vec![(404, r#"{"error":"no such server"}"#)],
            ),
        ],
        vec![
            case(&["overlays", "list"]),
            case(&["overlays", "show", "tools"]),
            case(&["overlays", "show", "plain"]),
            case(&["overlays", "show", "missing"]),
            case(&["mcp", "list"]),
            case(&["mcp", "show", "files"]),
            case(&["mcp", "show", "bare"]),
            case(&["mcp", "show", "missing"]),
            case(&["mcp", "tools", "files", "--station", "worker"]),
            case(&["mcp", "tools", "files"]),
            case(&["mcp", "tools", "gone"]),
        ],
    )
    .await;
}

const COMPARTMENT: &str = r#"{"id":"orchid","description":"Alpha\u0007","actions":["mission.status","product.read"],
  "min_clearance":"field",
  "limits":{"burst":null,"max_fanout":5,"rate":2.5,"sender_burst":"none"},
  "weakenings":["limits.rate is looser\u001b"],
  "covers":[{"entry":"operation:G","propagate":true},{"entry":"mission:G-1","propagate":false}],
  "read_in":[{"entry":"person:ada","propagate":true},{"entry":"group:ops","propagate":false}],
  "revision":"r1","writable":true}"#;
const COMPARTMENT_BARE: &str = r#"{"id":"plain","description":"","actions":[],"limits":null,
  "weakenings":[],"covers":[],"read_in":[],"revision":"r2","writable":false}"#;
const SAVED: &str = r#"{"id":"orchid","weakenings":[]}"#;

#[tokio::test]
async fn compartments_send_and_print_what_the_fixture_records() {
    let listed: &'static str =
        Box::leak(format!("[{COMPARTMENT},{COMPARTMENT_BARE}]").into_boxed_str());
    stand_in::check(
        "config_compartments.txt",
        include_str!("fixtures/config_compartments.txt"),
        vec![
            ("GET /v1/user/compartments", vec![(200, listed)]),
            ("GET /v1/user/compartments/orchid", vec![(200, COMPARTMENT)]),
            (
                "GET /v1/user/compartments/plain",
                vec![(200, COMPARTMENT_BARE)],
            ),
            (
                "GET /v1/user/compartments/fresh",
                vec![(404, r#"{"error":"not found"}"#)],
            ),
            (
                "GET /v1/user/compartments/hidden",
                vec![(403, r#"{"error":"forbidden"}"#)],
            ),
            ("PUT /v1/user/compartments/orchid", vec![(200, SAVED)]),
            ("PUT /v1/user/compartments/plain", vec![(200, SAVED)]),
            ("PUT /v1/user/compartments/fresh", vec![(200, SAVED)]),
            (
                "PUT /v1/user/compartments/hidden",
                vec![(
                    400,
                    r#"{"error":"limits.rate must be above 0, or \"none\""}"#,
                )],
            ),
            (
                "PUT /v1/user/compartments/orchid/covers/operation:G",
                vec![(200, SAVED)],
            ),
            (
                "DELETE /v1/user/compartments/orchid/covers/operation:G",
                vec![(200, SAVED)],
            ),
            (
                "PUT /v1/user/compartments/orchid/read-in/person:ada",
                vec![(200, SAVED)],
            ),
            (
                "DELETE /v1/user/compartments/orchid/read-in/person:ada",
                vec![(200, SAVED)],
            ),
            ("DELETE /v1/user/compartments/orchid", vec![(204, "")]),
        ],
        vec![
            case(&["compartments"]),
            case(&["compartments", "show", "orchid"]),
            case(&["compartments", "show", "plain"]),
            case(&["compartments", "show", "hidden"]),
            case(&["compartments", "set", "orchid"]),
            case(&[
                "compartments",
                "set",
                "orchid",
                "--description",
                "new \"words\"",
                "--actions",
                "mission.read,cable.send",
                "--min-clearance",
                "desk",
                "--max-fanout",
                "none",
            ]),
            case(&["compartments", "set", "orchid", "--max-fanout", "12"]),
            case(&["compartments", "set", "orchid", "--max-fanout", "many"]),
            case(&["compartments", "set", "plain"]),
            case(&[
                "compartments",
                "set",
                "fresh",
                "--description",
                "d",
                "--actions",
                "mission.status",
            ]),
            case(&["compartments", "set", "hidden", "--description", "x"]),
            case(&["compartments", "cover", "orchid", "operation:G"]),
            case(&[
                "compartments",
                "cover",
                "orchid",
                "operation:G",
                "--no-propagate",
            ]),
            case(&["compartments", "uncover", "orchid", "operation:G"]),
            case(&["compartments", "read-in", "orchid", "person:ada"]),
            case(&[
                "compartments",
                "read-in",
                "orchid",
                "person:ada",
                "--no-propagate",
            ]),
            case(&["compartments", "read-out", "orchid", "person:ada"]),
            case(&["compartments", "remove", "orchid"]),
        ],
    )
    .await;
}

const LEDGER_CONTEXT: &str = r#"{"mission":"m-1","operation":"G","updated_at":3.5,"cut":0,
  "lines":2,"summary":"a\nsummary","first_line":0,"mid_turn":false,"content":"line one\nline two\n"}"#;
const LEDGER_FULL: &str = r#"{"mission":"m-1","operation":"G","updated_at":3.5,"cut":0,"lines":1,
  "bytes":17,"content":"no newline at end"}"#;
const LEDGER_EMPTY: &str = r#"{"mission":"m-1","operation":"G","updated_at":3.5,"cut":0,"lines":0,
  "summary":null,"first_line":0,"mid_turn":false,"content":""}"#;
const PRODUCTS: &str = r#"{"mission":"m-1","operation":"G","state":"done","role":"writer","agent":"003",
  "attempts":2,"created":"2026-01-02T03:04:05Z","blocked":"held\u0007",
  "outcome_untrusted":{"state":"done","branch":"work/x","summary":"did \"it\""},
  "cx_report_untrusted":"report\u001b text",
  "refs":{"branch":"work/x","commit":"abc123"},"note":"another Operation's words"}"#;
const PRODUCTS_BARE: &str = r#"{"mission":"m-2","operation":null,"state":"new","role":null,"agent":null,"attempts":0,"created":"c"}"#;
const PROBED: &str =
    r#"{"operation_id":"G","mission_id":"uid-1","number":2,"run_id":"run-9","requested_at":12.5}"#;

#[tokio::test]
async fn ledger_keys_probe_and_products_send_and_print_what_the_fixture_records() {
    stand_in::check(
        "config_misc.txt",
        include_str!("fixtures/config_misc.txt"),
        vec![
            (
                "GET /v1/user/operations/G/missions/m-1/ledger",
                vec![
                    (200, LEDGER_CONTEXT),
                    (200, LEDGER_FULL),
                    (200, LEDGER_EMPTY),
                    (200, LEDGER_FULL),
                ],
            ),
            ("DELETE /v1/user/keys/k1", vec![(200, "{}")]),
            (
                "DELETE /v1/user/keys/k2",
                vec![(403, r#"{"error":"not your key"}"#)],
            ),
            (
                "POST /v1/user/operations/G/missions/m-1/probe",
                vec![(200, PROBED)],
            ),
            (
                "POST /v1/user/operations/G/missions/m-2/probe",
                vec![(409, r#"{"error":"the latest run is not verifying"}"#)],
            ),
            ("GET /v1/missions/m-1/products", vec![(200, PRODUCTS)]),
            ("GET /v1/missions/m-2/products", vec![(200, PRODUCTS_BARE)]),
        ],
        vec![
            case(&["ledger", "context", "m-1", "--operation", "G"]),
            case(&["ledger", "context", "m-1", "--operation", "G", "--full"]),
            case(&["ledger", "context", "m-1", "--operation", "G"]),
            case(&[
                "ledger",
                "export",
                "m-1",
                "--operation",
                "G",
                "-o",
                "/nonexistent-directory/ledger.txt",
            ]),
            case(&["keys", "revoke", "k1"]),
            case(&["keys", "revoke", "k2"]),
            case(&[
                "missions",
                "probe",
                "m-1",
                "--operation",
                "G",
                "--wait",
                "0",
            ]),
            case(&[
                "missions",
                "probe",
                "m-2",
                "--operation",
                "G",
                "--wait",
                "0",
            ]),
            case(&["missions", "products", "m-1"]),
            case(&["missions", "products", "m-2"]),
        ],
    )
    .await;
}
