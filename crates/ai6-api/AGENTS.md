# `ai6-api` — API header

Provider kinds as Guatiao traits and the values their slots carry. `#![forbid(unsafe_code)]`.
Depends on `guatiao` (feature `provider`) and `serde` only.

| Module | Kind (`name =`) | Items |
| --- | --- | --- |
| `source` | `ai6_source` | `Source`, `SourceItem`, `SourcePoll`, `SourceBatch` |
| `tracker` | `ai6_tracker` | `Tracker`, `TrackerCapabilities`, `TrackerIssue`, `Reply*`, `Tracker*`, `Source*` read types |
| `safehouse` | `ai6_safehouse`, `ai6_safehouse_run` | `SafeHouseProvider`, `SafeHouseRun`, `SafeHouseSpec` and the values of its slots |

Slot order is the ABI: a slot is appended with a default body, never reordered. The kinds as
data for providers in other languages are in `crates/ai6/kinds.json`.
