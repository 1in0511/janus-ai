#!/usr/bin/env python3
"""Download the recorded runs that the context benchmark replays.

usage: fetch.py RAW_DIR

They are what four coding agents published with their results on SWE-bench Verified, in the
benchmark's public bucket: every fourth task of each. Files already there are kept.
"""
import concurrent.futures
import os
import re
import sys
import urllib.parse
import urllib.request

BUCKET = "https://swe-bench-submissions.s3.amazonaws.com/"
# The name used in the results, and the folder of the submission.
SOURCES = {
    "claude4opus_tools": "verified/20250522_tools_claude-4-opus/trajs/",
    "gpt5_openhands": "verified/20250807_openhands_gpt5/trajs/",
    "opus45_sonar": "verified/20251205_sonar-foundation-agent_claude-opus-4-5/trajs/",
    "kimik2_openhands": "verified/20250716_openhands_kimi_k2/trajs/",
}
EVERY = 4


def get(url):
    with urllib.request.urlopen(url, timeout=120) as answer:
        return answer.read()


def listed(folder):
    """(key, size) of every file in a folder of the bucket."""
    files, token = [], None
    while True:
        query = {"list-type": "2", "prefix": folder}
        if token:
            query["continuation-token"] = token
        page = get(BUCKET + "?" + urllib.parse.urlencode(query)).decode()
        for key, size in re.findall(r"<Key>(.*?)</Key>.*?<Size>(\d+)</Size>", page):
            files.append((key, int(size)))
        found = re.search(r"<NextContinuationToken>(.*?)</NextContinuationToken>", page)
        if not found:
            return files
        token = found.group(1)


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    raw = sys.argv[1]
    os.makedirs(raw, exist_ok=True)
    wanted = []
    for source, folder in SOURCES.items():
        for key, size in sorted(listed(folder))[::EVERY]:
            path = os.path.join(raw, f"{source}__{os.path.basename(key)}")
            if not os.path.exists(path) or os.path.getsize(path) != size:
                wanted.append((key, path))
    print(f"{len(wanted)} files to fetch")

    def fetch(item):
        key, path = item
        body = get(BUCKET + urllib.parse.quote(key))
        # Written under another name first, so that a file is there whole or not at all.
        with open(path + ".part", "wb") as file:
            file.write(body)
        os.replace(path + ".part", path)
        return len(body)

    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        print(f"{sum(pool.map(fetch, wanted)) / 1e6:.0f} MB fetched")


if __name__ == "__main__":
    main()
