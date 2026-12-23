# What the model sees

A model remembers nothing between two calls. Before every call an agent has to decide what
to send again, and that decides what the call costs, how long the work can go on and
whether the model still knows what it is doing.

Most agents send the conversation as it is until the window is nearly full, then let a
model write a summary and go on from there. That is simple, and it has three weak spots:
the bill grows with the square of the length, whatever the summary leaves out is gone, and
the summary throws away the prompt cache just when the conversation is at its largest.

Janus keeps one record of everything that happened and builds a **frame** from it before
each call. The frame has a bounded size and is made by fixed rules: no model writes a
summary, nothing is removed from the record, and whatever a frame leaves out can be read
back with one tool, `recall`.

- [What a frame holds](#what-a-frame-holds)
- [When older rounds are folded](#when-older-rounds-are-folded)
- [After a pause](#after-a-pause)
- [Reading back](#reading-back)
- [What it costs and what stays in view](#what-it-costs-and-what-stays-in-view)
- [Limits](#limits)
- [Where the code is](#where-the-code-is)

## What a frame holds

The record is one list in the order things happened: what you asked, the rounds of tool
calls that followed, the reply, your next message. A frame shows it in three parts.

1. **The system text** and the tool definitions.
2. **The folded part**, everything before the *cut*:
   - the last requests and replies as text, older ones as an index with one line each;
   - every tool call as one line that says what was done, to what, and what came of it;
   - a short account of where the current request stands: files changed, the last result of
     commands that were run more than once, processes that are still running.
3. **Everything after the cut**, word for word as it was first sent.

The lines of the folded part are written by code from the call and its result:

```text
[tool:31] read_file src/net/client.rs:120-310 of 842
[tool:32] search_files "retry_after" in src -> 6 in src/net/client.rs:88,141,203 src/net/limits.rs:17,40,41
[note:19] The limiter sleeps while it holds the lock; that is the stall from the report.
[tool:33] edit_file src/net/limits.rs -> +9 -4 lines
[tool:34] run_command `cargo test -p net` -> exit 101: error[E0499]: cannot borrow `*self` as mutable … error: could not compile `net`
[tool:35] run_command `grep -rn "Limiter::new" .` -> exit 0: 14 lines; files: ./src/net/mod.rs, ./tests/limits.rs
```

What the model wrote beside its calls stays as a note, and the system text asks it to write
down there what it will need from a result. The user's answers, a loaded skill and the
rules of a folder stay in full, because they go on applying.

## When older rounds are folded

Services keep the beginning of a request in a cache and charge a small part of the price
for it when the next request begins the same way: a tenth or a twentieth for most, and a
few of them charge a little more for what is new. So a frame only ever grows at its end,
from one call to the next and from one request to the next, until folding something is worth
more than the cache.

Folding is a purchase. It makes every later call smaller, and it has to be paid for once,
because everything after the cut is then new to the service. Nobody knows how many calls
are still to come, but the question is an old one: rent skis or buy them, without knowing
how often you will go. Renting until the rent adds up to the price, and buying then, never
costs more than twice what perfect foresight would have paid. Janus does the same:

> Fold when the rounds that could go have cost, in cached reads since the last fold, as much
> as it would cost to send again what stays.

With `R` for the price of a cached token and `W` for a new one, `stale` for the tokens that
folding would take out and `again` for those after the cut that would have to be sent once
more, that is

```text
Σ over the calls since the last fold (stale · R)  ≥  again · (W − R)
```

The prices are those of the model in use, so the same conversation folds more often where
cached tokens are dear than where they are nearly free. What stays is the newest round,
whatever it takes, and up to 24,000 tokens before it. If a frame would outgrow its budget,
nine tenths of what the model takes and at most 200,000 tokens, the oldest rounds fold at
once.

## After a pause

A service forgets: after five minutes, half an hour or some hours, depending on whose it is.
The next call then pays the full price for everything, wherever the cut is. That is the
moment to choose freely.

The frame is then laid out from nothing. Instead of the latest rounds it shows in full those
most likely to be needed again, up to 16,000 tokens of them: the result of a search or
a listing rather than a file that was read again since, a small one rather than a large one,
a file that the last few rounds worked on, and what is recent rather than what is old. The
weights are fitted to 500 recorded runs of four different agents, and hold for each of them
when they are fitted to the other three.

## Reading back

`recall` reaches the whole record:

| Call | Returns |
| --- | --- |
| `ref: "tool:12"` | The result of that call, a page at a time |
| `ref: "tool:12/call"` | Its arguments: the text of an edit, a long command |
| `ref: "tool:3-40"` | One line for each of these calls |
| `ref: "note:3"` | What the model wrote beside its calls |
| `ref: "request:1"` | An earlier request with its reply and calls |
| `query: "retry_after"` | Lines with this text anywhere in the record, the newest first; without one, lines with all of the words, then with some; regular expressions work too |

A page never takes more than its share of the frame, so reading back cannot push out what
the model is working on.

## What it costs and what stays in view

Both can be measured without calling a model. The runs that coding agents published with
their SWE-bench results say what each round did: which commands ran, what they printed,
which lines were replaced. Janus replays 499 of them, 23,002 rounds of four agents, through
the code that builds its frames, prices every request with the rules of the service's
cache, and checks each call: is everything it quotes from earlier rounds, such as the line
it replaces, a path or the name of a function, still in the frame?

- **cost**: what the input of the run costs, in percent of sending the whole conversation
  with every call. Both sides use the cache.
- **whole**: the share of the calls quoting something from earlier rounds that have all of
  it in view. For the others the model has to call `recall` or read the file again.

The other usual way to keep a long conversation within the window is to let the model write a
summary of it and to go on from that. The second column of each window is that way: once a
request would take more than 85% of the window, a call sums everything up in 2,500 tokens,
paid at five times the price of input, and the conversation goes on from what the user said
and the summary.

A cached token costs a tenth of a new one here. Each cell is the **cost** and what is still
**whole**, both in percent:

| | 200K: Janus | summaries | 64K: Janus | summaries | 32K: Janus | summaries |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| One task | 99 · 99.5 | 100 · 100 | 99 · 99.4 | 94 · 98.0 | 82 · 95.1 | 80 · 87.7 |
| One task in six requests | 91 · 98.3 | 100 · 100 | 91 · 98.1 | 93 · 97.9 | 73 · 92.6 | 79 · 87.2 |
| the same, with a pause before each request | 73 · 96.6 | 100 · 100 | 73 · 96.5 | 94 · 97.9 | 58 · 92.1 | 75 · 87.2 |
| Five tasks in one request | 59 · 99.5 | 83 · 98.6 | 52 · 99.0 | 40 · 92.0 | 30 · 91.7 | 32 · 79.7 |
| Five tasks in one chat | 49 · 99.5 | 83 · 98.6 | 45 · 99.2 | 40 · 92.7 | 30 · 93.8 | 31 · 81.9 |
| the same, with pauses | 41 · 99.5 | 84 · 98.6 | 39 · 99.1 | 39 · 92.7 | 27 · 93.6 | 30 · 81.9 |
| Forty questions, then a task | 75 · 99.3 | 100 · 100 | 73 · 98.8 | 79 · 88.2 | 56 · 92.3 | 64 · 79.4 |
| the same, with pauses | 54 · 99.4 | 100 · 100 | 49 · 99.2 | 92 · 88.2 | 42 · 92.4 | 71 · 79.4 |

- A single task is short enough that nothing has to go. The longer the chat, the more Janus
  saves, and what the model quotes stays in view.
- On a window that fills up, a summary can cost less, because it throws everything out at once.
  Then one call in thirteen misses what it quotes instead of one in a hundred, and what it
  does to find that again is not in the cost. A summary may name some of it; it counts as holding
  nothing word for word.
- With a cached token at a twentieth and new ones at 1.25 times the plain price, the first
  column reads 101, 98, 75, 71, 62, 44, 87 and 53.

## Seeing it

The meter beside the message field, `21.3K / 200K`, opens a panel that says what the last
call held: the descriptions of the tools, earlier requests, how many steps are folded into a
line and how many are there in full, and how much of it the service read from its cache. **See
what was sent** lists the messages of that call word for word.

## Limits

- What a command prints beyond 64 KiB in each of its two streams is not kept: the first
  16 KiB and the last 48 KiB are.
- In the index, an earlier request keeps 1,200 characters, the last third of them from its end.
  A rule stated in the middle of a very long message, many requests ago, is then only a `recall`
  away and not in view.
- Pictures: the latest four stay in the frame.
- The measurement counts what is quoted word for word. A model can also rely on something it
  does not quote, and a model that finds a fact missing may go wrong instead of looking it
  up. Neither shows in these numbers.
- The runs come from tasks of 10 to 100 rounds; the long scenarios are several of them, on the
  same repository, joined together.

## Where the code is

| | |
| --- | --- |
| [`crates/context`](../crates/context) | The arithmetic: budgets, the rule for folding, the choice after a pause. No dependencies, no `unsafe`, tested against a simple reference |
| [`src/agent/runtime/timeline`](../src/agent/runtime/timeline) | The record, the frame built from it, the lines of folded calls, `recall` |
| [`src/agent/runtime/agent_loop.rs`](../src/agent/runtime/agent_loop.rs) | The loop that builds a frame, calls the model and runs the tools |
| [`script/context-bench`](../script/context-bench) | The recorded runs and how to replay them |

`JANUS_TRACE=1` prints the size of every frame, where its cut is and how much of it the
service read from its cache.
