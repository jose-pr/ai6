// What the Registry wrote before these records were typed, for the same values.
// The file Registry stores indented JSON and the SQL Registry compact JSON.

/// A brief with every key its data has ever carried, and two a person dropped in by hand.
const BRIEF_INDENTED: &str = r#"{
  "title": "Resolve github item o/r#7",
  "body": "quoted text",
  "id": "o/r#7",
  "source": "source:github",
  "operation": "G",
  "agent": null,
  "role": "developer",
  "tags": [
    "a"
  ],
  "stations": [
    "s1"
  ],
  "priority": 3,
  "url": "https://tracker.example/7",
  "data": {
    "aaa-by-hand": true,
    "asked_at": 1764547200,
    "compartment": "KESTREL",
    "deliverables": [
      "branch",
      "file:out.txt"
    ],
    "exposure": [
      "brief:source",
      "cable:008"
    ],
    "follow_up": {
      "tracker": "github",
      "item": "o/r#31"
    },
    "from_operation": "G",
    "mission_review": {
      "mission": "m-1",
      "gate": "output",
      "iteration": 1,
      "round": 2,
      "seat": 0
    },
    "retakes": 2,
    "review": {
      "plan": "one",
      "output": "two"
    },
    "sleeper": {
      "operation": "G",
      "name": "nightly",
      "window": "20261025T0300Z",
      "manual": {
        "by": "ana"
      },
      "event": {
        "source": "gh",
        "event": "opened",
        "item": "o/r#5"
      },
      "standing": true,
      "resume": true,
      "definition": "abc"
    },
    "source": {
      "provider": "github",
      "item": "o/r#7",
      "operation": "G",
      "fingerprint": "f1"
    },
    "vetting_review": {
      "brief": {
        "key": "k",
        "digest": "sha256:d"
      }
    },
    "zz": {
      "nested": [
        1,
        2.5,
        null
      ]
    }
  },
  "created": "2026-12-01T00:00:00Z",
  "version": 1
}"#;
const BRIEF_COMPACT: &str = r#"{"title":"Resolve github item o/r#7","body":"quoted text","id":"o/r#7","source":"source:github","operation":"G","agent":null,"role":"developer","tags":["a"],"stations":["s1"],"priority":3,"url":"https://tracker.example/7","data":{"aaa-by-hand":true,"asked_at":1764547200,"compartment":"KESTREL","deliverables":["branch","file:out.txt"],"exposure":["brief:source","cable:008"],"follow_up":{"tracker":"github","item":"o/r#31"},"from_operation":"G","mission_review":{"mission":"m-1","gate":"output","iteration":1,"round":2,"seat":0},"retakes":2,"review":{"plan":"one","output":"two"},"sleeper":{"operation":"G","name":"nightly","window":"20261025T0300Z","manual":{"by":"ana"},"event":{"source":"gh","event":"opened","item":"o/r#5"},"standing":true,"resume":true,"definition":"abc"},"source":{"provider":"github","item":"o/r#7","operation":"G","fingerprint":"f1"},"vetting_review":{"brief":{"key":"k","digest":"sha256:d"}},"zz":{"nested":[1,2.5,null]}},"created":"2026-12-01T00:00:00Z","version":1}"#;

/// The metadata of a lease, as it is stored: a role of `null` is kept.
const LEASE_META: &str = r#"{"agent":"007","mission_id":"m-1","operation":"G","role":null}"#;

/// A filed outcome per kind of filer: its name, whether it was filed done, the file Registry's text,
/// the SQL Registry's text, and the product another Operation reads of the Mission.
const OUTCOMES: [(&str, bool, &str, &str, &str); 7] = [
    (
        "done",
        true,
        r#"{
  "state": "done",
  "mission_id": "m-1",
  "run_ids": [
    "r-1",
    "r-2"
  ],
  "agent": "007",
  "branch": "ai6/work",
  "starting_commit": null,
  "denials": [
    {
      "tool": "Write",
      "target": "/w/a.txt",
      "policy": "rules"
    },
    {
      "tool": "Bash",
      "policy": "rules"
    }
  ],
  "trial": {
    "passed": null,
    "baseline": "c"
  },
  "reason": "x",
  "reason_from_harness": true,
  "final_report": "All good.",
  "verdict": {
    "verdict": "confirmed",
    "note": "n",
    "by": "ana",
    "at": 1.5
  },
  "summary": "did it"
}"#,
        r#"{"state":"done","mission_id":"m-1","run_ids":["r-1","r-2"],"agent":"007","branch":"ai6/work","starting_commit":null,"denials":[{"tool":"Write","target":"/w/a.txt","policy":"rules"},{"tool":"Bash","policy":"rules"}],"trial":{"passed":null,"baseline":"c"},"reason":"x","reason_from_harness":true,"final_report":"All good.","verdict":{"verdict":"confirmed","note":"n","by":"ana","at":1.5},"summary":"did it"}"#,
        r#"{"mission":"mission-done","operation":"G","state":"done","role":"developer","agent":"007","attempts":0,"created":"2026-12-01T00:00:00Z","outcome_untrusted":{"state":"done","branch":"ai6/work","reason":"x","summary":"did it"},"refs":{"branch":"ai6/work"}}"#,
    ),
    (
        "cancel",
        false,
        r#"{
  "state": "failed",
  "mission_id": "m-2",
  "reason": "cancel not confirmed",
  "station": "worker",
  "run_id": null,
  "cancel_requested_at": 1700000000.5
}"#,
        r#"{"state":"failed","mission_id":"m-2","reason":"cancel not confirmed","station":"worker","run_id":null,"cancel_requested_at":1700000000.5}"#,
        r#"{"mission":"mission-cancel","operation":"G","state":"failed","role":"developer","agent":null,"attempts":0,"created":"2026-12-01T00:00:00Z","outcome_untrusted":{"state":"failed","reason":"cancel not confirmed"}}"#,
    ),
    (
        "keep",
        false,
        r#"{
  "state": "failed",
  "reason": "gave up",
  "settled_by": "charge:M"
}"#,
        r#"{"state":"failed","reason":"gave up","settled_by":"charge:M"}"#,
        r#"{"mission":"mission-keep","operation":"G","state":"failed","role":"developer","agent":null,"attempts":0,"created":"2026-12-01T00:00:00Z","outcome_untrusted":{"state":"failed","reason":"gave up"}}"#,
    ),
    (
        "placement",
        false,
        r#"{
  "state": "failed",
  "reason": "no available Agent",
  "placement": true
}"#,
        r#"{"state":"failed","reason":"no available Agent","placement":true}"#,
        r#"{"mission":"mission-placement","operation":"G","state":"failed","role":"developer","agent":null,"attempts":0,"created":"2026-12-01T00:00:00Z","outcome_untrusted":{"state":"failed","reason":"no available Agent"}}"#,
    ),
    (
        "lost",
        false,
        r#"{
  "state": "lost",
  "reason": "station s went dark; 2 attempts spent",
  "recovered_by": "hq"
}"#,
        r#"{"state":"lost","reason":"station s went dark; 2 attempts spent","recovered_by":"hq"}"#,
        r#"{"mission":"mission-lost","operation":"G","state":"failed","role":"developer","agent":null,"attempts":0,"created":"2026-12-01T00:00:00Z","outcome_untrusted":{"state":"lost","reason":"station s went dark; 2 attempts spent"}}"#,
    ),
    (
        "refused",
        false,
        r#"{
  "state": "refused",
  "mission_id": "m-6",
  "reason": "r",
  "refused_by": "ops",
  "refused_at": 12.5,
  "vetting": {
    "verdict": "hold",
    "findings": [
      {
        "kind": "duplicate",
        "detail": "d",
        "related": "G-3"
      }
    ]
  }
}"#,
        r#"{"state":"refused","mission_id":"m-6","reason":"r","refused_by":"ops","refused_at":12.5,"vetting":{"verdict":"hold","findings":[{"kind":"duplicate","detail":"d","related":"G-3"}]}}"#,
        r#"{"mission":"mission-refused","operation":"G","state":"failed","role":"developer","agent":null,"attempts":0,"created":"2026-12-01T00:00:00Z","outcome_untrusted":{"state":"refused","reason":"r"}}"#,
    ),
    (
        "withdrawn",
        false,
        r#"{
  "state": "withdrawn",
  "mission_id": "m-7",
  "reason": "withdrawn by ops",
  "withdrawn_by": "ops",
  "withdrawn_at": 13.0
}"#,
        r#"{"state":"withdrawn","mission_id":"m-7","reason":"withdrawn by ops","withdrawn_by":"ops","withdrawn_at":13.0}"#,
        r#"{"mission":"mission-withdrawn","operation":"G","state":"failed","role":"developer","agent":null,"attempts":0,"created":"2026-12-01T00:00:00Z","outcome_untrusted":{"state":"withdrawn","reason":"withdrawn by ops"}}"#,
    ),
];
