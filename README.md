# Codex Session Selector

A local TUI for indexing, finding, and replaying Codex rollout sessions.
It reads `~/.codex/sessions`, keeps a local SQLite search index, and replays a
selected JSONL timeline without uploading session data.

https://github.com/user-attachments/assets/1885c129-d20a-4def-982f-3eb829745c11

## Quickstart

Install the single executable, then open the selector:

```bash
cargo install codex-session-selector
select-codex-session
```

The first run refreshes `~/codex-session-info.sqlite3` from
`~/.codex/sessions`. Select a row with `Enter`; the replay closes back into the
selector with its search and selection intact.

Verify an installed version:

```bash
select-codex-session --version
```

## Daily use

```bash
# Open the selector and refresh its default local index.
select-codex-session

# Show sessions that normally stay hidden.
select-codex-session --include-subsessions --include-empty-messages

# Use a different index file or leave it unchanged.
select-codex-session --db /tmp/sessions.sqlite3
select-codex-session --no-refresh

# Replay one rollout directly.
select-codex-session replay ~/.codex/sessions/2026/08/07/rollout-....jsonl

# Start replay with command-execution entries visible.
select-codex-session --include-exec
```

Rows show the indexed file modification time in UTC, newest first. Press `s` to sort or filter by column. In replay, `/` searches entries and `n` / `N` navigate matches.

The selector searches session metadata by default. Press `/` to search, `Tab`
to select metadata or a content scope, and `e` to choose whether the next
replay shows command-execution entries. With `--include-subsessions`, list rows
are labelled `[MAIN]` or `[SUB]`. See the [manual](MANUAL.md) for every
key binding and the FTS query syntax.

## How it works

```text
~/.codex/sessions/*.jsonl  ->  ~/codex-session-info.sqlite3  ->  selector / replay
```

- Refreshing is incremental: unchanged JSONL files are not reparsed.
- The index stores sessions, normalized messages, and command-execution events.
- Subsessions and sessions without a non-empty first message are stored but
  hidden by default; the corresponding selector options reveal them.
- All index writes are transactional. Replay reads the selected JSONL directly.
- The index and replay operate locally; this tool has no hosted service or
  session upload path.

## Commands

| Command | Purpose |
| --- | --- |
| `select-codex-session` | Refresh and open the session selector. |
| `select-codex-session index` | Refresh or rebuild the local SQLite index. |
| `select-codex-session replay [PATH]` | Replay a JSONL file, or stdin when `PATH` is omitted. |

Useful selector options:

| Option | Effect |
| --- | --- |
| `--db PATH` | Use a specific SQLite index. |
| `--no-refresh` | Open the existing index without updating it. |
| `--include-subsessions` | Show subagent sessions. |
| `--include-empty-messages` | Show sessions with no first user message. |
| `--include-exec` | Initially show execution entries in replay. |
| `--print-path` | Print the selected JSONL path rather than replaying it. |

For custom source paths, forced rebuilds, external compatibility commands, and
all command options, see [MANUAL.md](MANUAL.md).

## Compatibility

The first-message parser supports both Codex rollout record families:

- Legacy `event_msg` records with `payload.type = "user_message"`.
- Codex CLI v0.98.0+ `response_item` records with
  `payload.type = "message"` and `role = "user"`.

Subsessions are detected from `session_meta.payload.source.subagent`,
`thread_source == "subagent"`, or a non-empty `agent_role`.

Version 0.3.3 uses SQLite schema v6. On the next normal refresh, an existing
schema-v5 index reparses its stable source JSONL files so automatic AGENTS.md
and environment instructions cannot replace the first actual user request.

## Install and development

Building from source requires Rust 1.97 or newer. To install this checkout:

```bash
./install-bundle.sh
```

Set `CODEX_CLI_BIN_DIR` to choose the destination, or install directly from
Git with `cargo install --git https://github.com/widehyo1/codex-session-selector.git`.

For contributors, enable the repository hook and run the quality gate:

```bash
scripts/install-git-hooks.sh
scripts/check-before-commit.sh
```

## Project

- [Manual](MANUAL.md)
- [Changelog](CHANGELOG.md)
- [License](LICENSE)
- Repository: <https://github.com/widehyo1/codex-session-selector>
