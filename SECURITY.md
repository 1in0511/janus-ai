# Security policy

Janus lets a language model read and change files and run commands on your computer, so its safety boundaries matter. Please report weaknesses in them privately.

## Reporting a vulnerability

Use **Report a vulnerability** on the repository's [Security tab](https://github.com/1in0511/janus-ai/security/advisories/new). If that button is not there, open an issue titled "Security contact" with no details, and a maintainer will arrange a private channel. Do not describe the problem in a public issue.

Include what an attacker controls (for example a web page the model fetches, a file in the workspace, or a tool result), the steps to reproduce, and what they gain.

## What counts

- Escaping the command sandbox, or writing outside the workspace through the file tools
- Getting a command or a git hook to run outside the sandbox
- Sending conversation content, files or keys somewhere without the user acting, for example through content the model writes
- Exposing API keys beyond the local data folder

Known limits, described in the README, are not vulnerabilities by themselves: API keys are stored in plain text in the local data folder, commands can use the network unless that is turned off (and on macOS, with it off, can still reach a proxy running on the computer), commands can change `AGENTS.md` and skill files in the workspace (listed in their step like any file change), and tools run without asking unless approval is turned on.

## Supported versions

Fixes go into the latest release.
