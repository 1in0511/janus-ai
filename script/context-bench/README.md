# Context benchmark

Replays recorded runs of coding agents through the code that decides what a model sees
before each call, and measures two things:

- **cost**: what the service charges for the input of the run, in percent of sending the
  whole conversation with every call and never shortening it. Both sides use the service's
  prompt cache at its real prices.
- **whole**: the share of model calls that quote something from earlier rounds (a line they
  replace, a path, a name) and still have all of it in view. Whatever is not in view can be
  read back with `recall`, at the price of another call.

No model is called: the recordings already say what each round did, so a result depends only
on the frames, and two versions of the code can be compared exactly.

## Running it

```bash
python3 script/context-bench/fetch.py /tmp/runs
```

```bash
python3 script/context-bench/normalize.py /tmp/runs /tmp/runs.jsonl
```

```bash
JANUS_TRAJECTORIES=/tmp/runs.jsonl cargo test --release recorded_runs -- --ignored --nocapture
```

`fetch.py` downloads about 90 MB from the public bucket of SWE-bench: the runs that four
agents published with their results, every fourth task of each. `normalize.py` turns them into
one form, 499 runs with 23,002 rounds: the tool calls under Janus's names, their results as
Janus's tools give them, and what each call quotes from earlier rounds.

| Variable | Meaning |
| --- | --- |
| `WINDOW` | The model's context window in tokens; 200000 when not given. |
| `EVERY` | Take only every n-th run, for a quick look. |
| `ONLY` | Take only the scenarios whose name contains this text. |

The scenarios are: each run as one task; cut into 3 and into 6 requests of one chat; five tasks
on the same repository in one request and in one chat; and a task after forty questions that
took no tools. "The cache gone between requests" means that the service has forgotten the
chat by the time the next request comes, as after a break of a few minutes.

## The numbers behind the choice after a pause

```bash
python3 script/context-bench/worth.py /tmp/runs.jsonl
```

fits which earlier rounds the next ones quote again, once with all runs and once without each
of the four agents, and prints the numbers that `src/agent/runtime/timeline/worth.rs` and
`crates/context/src/policy.rt` rank rounds by.

[docs/context.md](../../docs/context.md) explains the mechanism and lists the results.
The test `frames_cost_less_than_sending_everything_and_keep_what_is_quoted_in_view` holds a
small made-up run to such numbers in every test run, without a download.
