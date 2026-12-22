#!/usr/bin/env python3
"""Fits which rounds of a recorded run are quoted again, and prints the numbers that
src/agent/runtime/timeline/worth.rs and crates/context/src/policy.rt rank rounds by.

A row is one earlier round at one point of a run. It counts as needed when one of the next
25 rounds quotes something that no round after it had shown, and that its line in the
folded part would not show either. A logistic regression gives the odds of that from the
round's age, size and subject; the odds fall with the logarithm of the age, not with the
age. A round is worth its odds per token it takes, so that all of it can be said as size:
100 is what twice the size takes away, and the lower the sum the better.

usage: worth.py RUNS.jsonl [EVERY]
RUNS.jsonl is what normalize.py writes; EVERY takes only every n-th run.
"""
import json, math, sys

AHEAD = 25              # rounds that count as soon
LAST_ROUNDS = 8         # rounds that say which files are at hand
NEAR = 500              # ages well below this, in tokens, are all alike
FOLDED = 40             # about what a folded call takes, in tokens
NAMES = ["constant", "age", "size", "found", "read", "command", "written", "read again", "at hand"]
KINDS = {"glob_files": 3, "search_files": 3, "read_file": 4, "run_command": 5,
         "edit_file": 6, "write_file": 6}


class Round:
    def __init__(self, recorded):
        call = recorded["calls"][0]
        arguments, result = json.loads(call["arguments"]), json.loads(call["output"])
        self.kind = KINDS.get(call["name"], 5)
        self.path = arguments.get("path")
        self.lines = None
        if self.kind == 4 and isinstance(result.get("content"), str):
            start = result.get("start_line") or 1
            self.lines = (start, start + result["content"].count("\n") + 1)
        texts = [recorded["text"]]
        for c in recorded["calls"]:
            strings(json.loads(c["arguments"]), texts)
            strings(json.loads(c["output"]), texts)
        self.text = "\n".join(texts)
        self.tokens = max(20, len(self.text) // 4 - FOLDED)
        subject = next((v for v in arguments.values() if isinstance(v, str)), "")
        self.label = recorded["text"] + "\n" + subject[:120]


def strings(value, out):
    if isinstance(value, str):
        out.append(value)
    elif isinstance(value, (list, dict)):
        for v in value.values() if isinstance(value, dict) else value:
            strings(v, out)


def rows_of(run):
    rounds = [Round(r) for r in run["rounds"]]
    needed = [[] for _ in rounds]
    for at, recorded in enumerate(run["rounds"]):
        for _, text in recorded["evidence"]:
            holder = next((i for i in range(at - 1, -1, -1) if text in rounds[i].text), None)
            if holder is not None and text not in rounds[holder].label:
                needed[holder].append(at)
    for now in range(12, len(rounds), 10):
        at_hand = {r.path for r in rounds[now - LAST_ROUNDS : now] if r.path}
        age = 0
        read_later = {}
        for i in range(now - 1, -1, -1):
            r = rounds[i]
            again = False
            if r.lines:
                start, end = r.lines
                later = read_later.setdefault(r.path, [])
                again = any(2 * (min(e, end) - max(s, start)) >= end - start for s, e in later)
                later.append(r.lines)
            x = [0.0] * len(NAMES)
            x[0], x[1], x[2] = 1.0, math.log2(age / NEAR + 1), math.log2(r.tokens / 500)
            x[r.kind] = 1.0
            x[7], x[8] = float(again), float(r.path in at_hand)
            yield x, any(now <= at < now + AHEAD for at in needed[i])
            age += r.tokens + FOLDED


def solve(matrix, vector):
    n = len(vector)
    m = [row[:] + [v] for row, v in zip(matrix, vector)]
    for i in range(n):
        pivot = max(range(i, n), key=lambda r: abs(m[r][i]))
        m[i], m[pivot] = m[pivot], m[i]
        for r in range(n):
            if r != i and m[i][i]:
                factor = m[r][i] / m[i][i]
                m[r] = [a - factor * b for a, b in zip(m[r], m[i])]
    return [m[i][n] / m[i][i] if m[i][i] else 0.0 for i in range(n)]


def odds(weights, x):
    z = sum(w * v for w, v in zip(weights, x))
    return 1 / (1 + math.exp(-max(-30.0, min(30.0, z))))


def fit(rows):
    """Logistic regression by Newton's method."""
    n = len(NAMES)
    weights = [0.0] * n
    for _ in range(12):
        # A little pull towards zero: the kinds and the constant say the same together.
        gradient = [1e-2 * w for w in weights]
        curve = [[1e-2 * (i == j) for j in range(n)] for i in range(n)]
        for x, needed in rows:
            p = odds(weights, x)
            for i, v in enumerate(x):
                if v:
                    gradient[i] += (p - needed) * v
                    for j, u in enumerate(x):
                        curve[i][j] += p * (1 - p) * v * u
        weights = [w - step for w, step in zip(weights, solve(curve, gradient))]
    return weights


def loss(weights, rows):
    total = 0.0
    for x, needed in rows:
        p = min(max(odds(weights, x), 1e-6), 1 - 1e-6)
        total -= math.log(p if needed else 1 - p)
    return total / len(rows)


def show(title, weights, rows):
    # A round twice the size is needed somewhat more often and takes twice the room.
    doubling = (math.log(2) - weights[2]) / 100
    of = dict(zip(NAMES, (w / doubling for w in weights)))
    numbers = [f"{name} {of['command'] - of[name]:+.0f}" for name in ("found", "read", "written")]
    numbers += [f"{name} {-of[name]:+.0f}" for name in ("read again", "at hand")]
    print(f"{title:26} {len(rows):6} rows  loss {loss(weights, rows):.4f}  "
          f"twice the age {-of['age']:.0f}  " + "  ".join(numbers))


def main():
    every = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    by_agent = {}
    with open(sys.argv[1], encoding="utf-8") as source:
        for i, line in enumerate(source):
            if i % every == 0:
                run = json.loads(line)
                by_agent.setdefault(run["source"], []).extend(rows_of(run))
    rows = [row for part in by_agent.values() for row in part]
    show("all", fit(rows), rows)
    # Each agent judged by what the others taught.
    for agent, own in sorted(by_agent.items()):
        others = [row for name, part in by_agent.items() if name != agent for row in part]
        show(f"without {agent}"[:28], fit(others), own)


main()
