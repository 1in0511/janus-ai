#!/usr/bin/env python3
"""Turn public coding-agent trajectories into one plain form a context policy can be
replayed on: for each task the request and its rounds, each round with what the model
said, its reasoning, its tool calls under Janus's tool names and argument shapes, the
results as Janus's tools give them, and the *evidence* of each round: the pieces of text
in its calls that came from earlier rounds, and so had to be in view (or be looked up
again) for the call to be written.

usage: normalize.py RAW_DIR OUT.jsonl
RAW_DIR holds what `fetch.py` saved, as SOURCE__INSTANCE.json or .txt.
"""
import json, os, re, sys

READ_LINES = 400          # most lines one read_file call returns
OUTPUT_BYTES = 65536      # most bytes a command's stream keeps


def text_of(content):
    if content is None:
        return ""
    if isinstance(content, str):
        return content
    return "".join(b.get("text", "") for b in content if isinstance(b, dict))


def dumps(value):
    # As serde_json writes it: keys sorted, no spaces, non-ASCII as is.
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))


NUMBERED = re.compile(r"^\s*(\d+)[\t:]\s?(.*)$")


def numbered(output):
    """(first line, lines) of a `cat -n` view."""
    first, lines = None, []
    for line in output.split("\n"):
        found = NUMBERED.match(line) if "\t" in line[:12] else None
        if found:
            if first is None:
                first = int(found.group(1))
            lines.append(found.group(2))
        elif first is not None:
            # A line break inside a line, or the note after the view.
            break
    return first, lines


def read_calls(path, output):
    """One read_file call and result per page of at most READ_LINES lines."""
    first, lines = numbered(output)
    if first is None:
        return [("read_file", {"path": path}, dumps({"error": output.strip()[:2000]}))]
    total = first + len(lines) - 1
    pages = []
    for at in range(0, len(lines), READ_LINES):
        part = lines[at : at + READ_LINES]
        start = first + at
        page = {
            "content": "\n".join(f"{start + i}: {line}" for i, line in enumerate(part)),
            "start_line": start,
            "total_lines": total,
        }
        if start + len(part) <= total:
            page["next_page_arguments"] = {
                "path": path, "start_line": start + len(part), "line_count": READ_LINES}
        pages.append(("read_file",
                      {"path": path, "start_line": start, "line_count": len(part)}, dumps(page)))
    return pages


def cut(output):
    data = output.encode()
    if len(data) <= OUTPUT_BYTES:
        return output, False
    head = data[:16384].decode("utf-8", "ignore")
    tail = data[len(data) - (OUTPUT_BYTES - 16384):].decode("utf-8", "ignore")
    left = len(data) - len(head.encode()) - len(tail.encode())
    return f"{head}\n[… {left} bytes left out …]\n{tail}", True


TRAILERS = [
    re.compile(r"\n?\[The command completed with exit code (-?\d+)\.\][\s\S]*$"),
    re.compile(r"\n?\[Command finished with exit code (-?\d+)\]\s*$"),
]


def command_result(output):
    code = 0
    for trailer in TRAILERS:
        found = trailer.search(output)
        if found:
            code = int(found.group(1))
            output = output[: found.start()]
            break
    shown, truncated = cut(output)
    result = {"elapsed_ms": 1000, "exit_code": code, "stderr": "", "stdout": shown,
              "timed_out": False, "truncated": truncated}
    if code:
        result["error"] = f"Command exit code: {code}"
    return dumps(result)


def edit_result(path, new, output):
    failed = re.search(r"(No replacement was performed|did not appear verbatim|ERROR|Error:|Multiple occurrences)", output)
    if failed:
        return dumps({"error": output.strip()[:1500]})
    return dumps({"path": path, "written_bytes": len(new.encode())})


def editor(arguments, output):
    command, path = arguments.get("command"), arguments.get("path", "")
    if command == "view":
        if re.search(r"files and directories up to", output[:300]):
            names = [line.split("\t")[-1] for line in output.split("\n")[1:] if line.strip()]
            return [("glob_files", {"path": path, "pattern": "**"},
                     dumps({"matches": names, "skipped_files": 0, "truncated": False}))]
        return read_calls(path, output)
    if command == "create":
        text = arguments.get("file_text") or ""
        return [("write_file", {"path": path, "content": text}, edit_result(path, text, output))]
    if command == "str_replace":
        old, new = arguments.get("old_str") or "", arguments.get("new_str") or ""
        return [("edit_file", {"path": path, "old_text": old, "new_text": new},
                 edit_result(path, new, output))]
    if command == "insert":
        new = arguments.get("new_str") or ""
        return [("edit_file", {"path": path, "old_text": "", "new_text": new},
                 edit_result(path, new, output))]
    return [("run_command", {"command": f"git checkout -- {path}"}, command_result(output[:4000]))]


def convert(name, arguments, output):
    if name in ("execute_bash", "bash"):
        return [("run_command", {"command": arguments.get("command") or ""}, command_result(output))]
    if name in ("str_replace_editor", "str_replace_based_edit_tool"):
        return editor(arguments, output)
    if name == "find_symbols":
        return [("search_files", {"pattern": next((str(v) for v in arguments.values()), "")},
                 dumps({"matches": output.split("\n"), "skipped_files": 0, "truncated": False}))]
    return [("run_command", {"command": name}, command_result(output))]


def from_messages(messages):
    """OpenAI-style messages, as OpenHands and Sonar publish them."""
    request, rounds, said = None, [], ""
    results = {}
    for m in messages:
        if m.get("role") == "tool":
            key = m.get("tool_call_id") or (m.get("additional_kwargs") or {}).get("tool_call_id")
            body = text_of(m.get("content"))
            if m.get("blocks"):
                body = "".join(b.get("text") or "" for b in m["blocks"])
            results[key] = body
    for m in messages:
        role = m.get("role")
        blocks = m.get("blocks") or []
        text = text_of(m.get("content")) or "".join(
            b.get("text") or "" for b in blocks if b.get("block_type") == "text")
        thinking = "".join(
            b.get("content") or "" for b in blocks if b.get("block_type") == "thinking")
        if role == "user" and request is None:
            request = text
        if role != "assistant":
            continue
        calls = m.get("tool_calls") or (m.get("additional_kwargs") or {}).get("tool_calls") or []
        converted = []
        for call in calls:
            function = call["function"]
            try:
                arguments = json.loads(function["arguments"] or "{}")
            except ValueError:
                arguments = {}
            if function["name"] == "think":
                said += (arguments.get("thought") or "") + "\n"
                continue
            if function["name"] == "finish":
                continue
            converted += convert(function["name"], arguments, results.get(call["id"], ""))
        said += text
        if converted:
            rounds.append({"text": said.strip(), "reasoning": thinking, "calls": converted})
            said = ""
    return request, rounds


INVOKE = re.compile(r'<invoke name="([^"]+)">(.*?)</invoke>', re.S)
PARAMETER = re.compile(r'<parameter name="([^"]+)">(.*?)</parameter>', re.S)


PREFIX = re.compile(r"(</?)[a-z]+:(function_calls|invoke|parameter)")


def from_text(source):
    """The plain text form the tools_claude submissions are published in."""
    source = PREFIX.sub(r"\1\2", source)
    rounds, at = [], 0
    while True:
        start = source.find("<function_calls>", at)
        if start < 0:
            break
        end = source.find("</function_calls>", start)
        if end < 0:
            break
        said = source[at:start].strip()
        results_start = source.find("<function_results>", end)
        next_call = source.find("<function_calls>", end)
        output = ""
        after = end + len("</function_calls>")
        if results_start >= 0 and (next_call < 0 or results_start < next_call):
            results_end = source.find("</function_results>", results_start)
            if results_end < 0:
                break
            output = source[results_start + len("<function_results>"):results_end]
            after = results_end + len("</function_results>")
        converted = []
        for name, body in INVOKE.findall(source[start:end]):
            arguments = dict(PARAMETER.findall(body))
            converted += convert(name, arguments, output)
        if converted:
            rounds.append({"text": said, "reasoning": "", "calls": converted})
        at = after
    return None, rounds


ROOTS = re.compile(r"(?:/testbed|/workspace/[A-Za-z0-9_.\-]+__[A-Za-z0-9_.\-]+)(?:/|(?=[\s\"':)\]]|$))")


def local(text):
    """Paths relative to the workspace, as Janus gives and takes them."""
    return ROOTS.sub("", text)


def localize(value):
    if isinstance(value, str):
        return local(value)
    if isinstance(value, dict):
        return {k: localize(v) for k, v in value.items()}
    if isinstance(value, list):
        return [localize(v) for v in value]
    return value


def strings(value, out):
    if isinstance(value, str):
        out.append(value)
    elif isinstance(value, list):
        for v in value:
            strings(v, out)
    elif isinstance(value, dict):
        for v in value.values():
            strings(v, out)


IDENTIFIER = re.compile(r"[A-Za-z_][A-Za-z0-9_]{5,}")
PATH = re.compile(r"[A-Za-z0-9_.\-]+(?:/[A-Za-z0-9_.\-]+)+")


def is_code(word):
    """Whether a word is a name from the code rather than one of the language: `python`
    and `import` need nobody to have read them somewhere."""
    return bool("_" in word.strip("_") or re.search(r"[a-z0-9][A-Z]|\d", word))


def evidence(call, seen, request):
    """What `call` quotes from earlier rounds: (kind, text) pairs."""
    name, arguments = call
    found = []

    def cite(kind, text):
        text = text.strip()
        if len(text) >= 4 and text in seen and text not in request:
            found.append((kind, text))

    if name == "edit_file":
        for line in arguments["old_text"].split("\n"):
            if re.search(r"\w{3}", line):
                cite("edit", line)
    if "path" in arguments:
        cite("path", arguments["path"])
    if name in ("run_command", "search_files"):
        source = arguments.get("command") or arguments.get("pattern") or ""
        for token in dict.fromkeys(PATH.findall(source)):
            cite("path", token)
        for token in dict.fromkeys(IDENTIFIER.findall(source)):
            if is_code(token):
                cite("name", token)
    return list(dict.fromkeys(found))


def main():
    raw, out = sys.argv[1:3]
    kept = 0
    issues = {}
    files = sorted(os.listdir(raw))
    parsed = []
    for name in files:
        source, _, rest = name.partition("__")
        instance = rest.rsplit(".", 1)[0]
        body = open(os.path.join(raw, name), encoding="utf-8", errors="replace").read()
        try:
            if name.endswith(".txt"):
                request, rounds = from_text(body)
            else:
                request, rounds = from_messages(json.loads(body))
        except ValueError as error:
            print(name, error, file=sys.stderr)
            continue
        if request:
            issues.setdefault(instance, request)
        parsed.append((source, instance, request, rounds))
    with open(out, "w", encoding="utf-8") as sink:
        for source, instance, request, rounds in parsed:
            request = local(request or issues.get(instance) or "")
            if len(rounds) < 8 or not request:
                continue
            seen = ""
            result = []
            for r in rounds:
                calls, cited = [], []
                for name, arguments, output in r["calls"]:
                    arguments = localize(arguments)
                    cited += evidence((name, arguments), seen, request)
                    calls.append({"name": name, "arguments": dumps(arguments),
                                  "output": dumps(localize(json.loads(output)))})
                text, reasoning = local(r["text"]), local(r["reasoning"])
                parts = [text]
                for call in calls:
                    strings(json.loads(call["arguments"]), parts)
                    strings(json.loads(call["output"]), parts)
                seen += "\n" + "\n".join(parts)
                result.append({"text": text, "reasoning": reasoning, "calls": calls,
                               "evidence": [list(e) for e in dict.fromkeys(cited)]})
            sink.write(json.dumps({"id": f"{source}__{instance}", "source": source,
                                   "instance": instance, "request": request,
                                   "rounds": result}, ensure_ascii=False) + "\n")
            kept += 1
    print(kept, "trajectories", file=sys.stderr)


main()
