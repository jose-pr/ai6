# Trial suite example

Make the fixture an independent Git repository. Use an empty directory for the fixture and copy
the two files under `fixture/` into it. This creates the baseline named in `suite.json`.

```sh
git -C "$fixture" init --initial-branch=main --object-format=sha1
git -C "$fixture" -c core.autocrlf=false add README.md items.txt
GIT_AUTHOR_DATE=2026-01-01T00:00:00Z GIT_COMMITTER_DATE=2026-01-01T00:00:00Z \
  git -C "$fixture" -c user.name="AI6 fixture" -c user.email=fixture@example.test \
  -c commit.gpgsign=false commit --no-verify -m "Trial fixture"
git -C "$fixture" rev-parse HEAD
```

Point the trial Operation's `path` at the fixture repository. See the
[trial documentation](../../docs/agents.md#trials) for its Theater and credentials.

```sh
ai6ctl trials --operation G register examples/trials/suite.json
ai6ctl trials --operation G suites
```

Save this request to a JSON file. Use an Agent and a route that your Station posts to the Operation.

```json
{
  "agent": "007",
  "route": {"handler": "claude", "model": "trial-model"},
  "work": {"kind": "suite", "suite": "text-files", "case": "count"}
}
```

To replay a finished Mission, use this `work` object with the same `agent` and `route` fields.

```json
{
  "kind": "replay",
  "mission": "G-1",
  "role": "case-officer",
  "budget": {"turns": 2, "tokens": 16000, "estimate_micro_usd": 10000},
  "grader": {"file": "count.txt", "equals": "4\n"}
}
```

```sh
ai6ctl trials --operation G queue trial-request.json
ai6ctl agents --operation G scorecard
```
