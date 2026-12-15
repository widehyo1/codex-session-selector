# Manual

This manual contains the detailed operational contract for
`select-codex-session`. Start with the [README](README.md) for installation and
the everyday workflow.

## Selector

The selector refreshes `~/codex-session-info.sqlite3` from
`~/.codex/sessions` unless `--no-refresh` is given. `--record-command` and
`--replay-command` are compatibility overrides: each is an executable path,
not a shell command.

```text
--db PATH
--record-command COMMAND
--replay-command COMMAND
--no-refresh
--quick-check
--include-subsessions
--include-empty-messages
--include-exec
--print-path
-h, --help
-V, --version
```

### Controls

| Key | Action |
| --- | --- |
| `j` / `k`, Up / Down | Move the selected session or scroll the focused message. |
| `d` / `u`, PageDown / PageUp | Move or scroll by half a pane. |
| `g` / `G`, Home / End | Go to the first or last session/message position. |
| `Tab` | Switch focus; while searching, cycle the search target. |
| `h` / `l`, Left / Right | Horizontally scroll session metadata. |
| `0` | Reset metadata horizontal scroll. |
| `/` | Start a search. |
| `s` | Focus the column header; use `1`–`5` or `h`/`l` to choose a column, `Enter` to cycle sort, and `/` to filter it. |
| `c` | Clear column filters and sorting. |
| `i` | Show full session details, including file modification time. |
| `e` | Toggle initial execution visibility for the next replay. |
| `Enter` | Replay the selected session. |
| `y` | Copy a resume command including the session working directory. |
| `?` | Open help. |
| `q`, Ctrl-C, Esc | Quit, or leave search/help when active. |

The default view hides subsessions and rows without a non-empty first user
message. `--include-subsessions` and `--include-empty-messages` change only
the visible set; the canonical index always stores every valid session.
When `--include-subsessions` is active, every list row is prefixed with
`[MAIN]` or `[SUB]`.

## Search

Rows show indexed file modification time in UTC and default to newest first. Column filters match all words, ignoring case. Modified time reflects the last index refresh.


Metadata search is case-insensitive all-term substring matching across the
first message, cwd, repository URL, branch, timestamp, and date. Content
search uses persistent FTS5/BM25 indexes over normalized user messages, agent
messages, execution commands, and execution outputs.

Use `Tab` during a search to choose `metadata`, `content:all`, `content:user`,
`content:agent`, or `content:exec`. Bare terms use AND and token-prefix
matching: `fix read` finds “Fix README parser”; `"readme parser"` is an exact
phrase; whitespace-delimited `|` separates OR groups. The FTS tokenizer is
Unicode `unicode61`, so Korean words without spaces are single tokens.

The right pane always displays the selected session's first user message, not
a matched content excerpt. While searching, `e` is search text rather than an
execution-visibility command.

## Index

```bash
select-codex-session index
select-codex-session index --output /tmp/sessions.sqlite3
select-codex-session index --sessions-root /path/to/.codex/sessions
select-codex-session index --rebuild
```

```text
-o, --output PATH
--sessions-root PATH
--rebuild
--quick-check
--include-subsessions
--include-empty-messages
--include-exec
-h, --help
-V, --version
```

The three `index --include-*` options remain accepted for script compatibility
but do not affect canonical storage. The index stores subsessions, empty first
messages, and execution events regardless of those options.

Refresh fingerprints each source by path, size, and modification timestamp.
New and changed files are parsed; deleted sources and their derived rows are
removed in the same transaction. A file changing during both parse attempts is
deferred. If content changed while both file size and timestamp were restored,
run `index --rebuild`.

Unchanged refreshes skip SQLite `PRAGMA quick_check` by default. Refreshes
with new, changed, or deleted sources, schema migrations, and index rebuilds
still run it. Other consistency checks remain enabled on every refresh.
Use `select-codex-session --quick-check` or `select-codex-session index
--quick-check` to run it even when sources are unchanged. The selector option
requires the internal refresh and cannot be combined with `--no-refresh` or
`--record-command`.

## Replay

```bash
select-codex-session replay SESSION.jsonl
select-codex-session replay --include-exec SESSION.jsonl
jq -c . SESSION.jsonl | select-codex-session replay -
```

An omitted input path or `-` reads stdin. Replay normalizes supported user,
agent, and command-execution records once, then `e` changes only the in-memory
execution view.

| Key | Action |
| --- | --- |
| `j` / `k`, Up / Down | Move timeline selection or scroll detail. |
| `d` / `u`, PageDown / PageUp | Move or scroll by half a pane. |
| `g` / `G`, Home / End | Go to the first or last timeline/detail position. |
| `1` / `2` | Toggle timeline/detail fullscreen. |
| `/` | Filter timeline entries by search words and highlight matches. |
| `n` / `N` | Jump between matches in the detail pane. |
| `Esc` | Clear the search filter (after leaving fullscreen). |
| `f` | Toggle the focused pane fullscreen. |
| `e` | Toggle command-execution entries. |
| `y` | Copy detail text when the detail pane is focused. |
| `?`, `q`, Ctrl-C, Esc | Help and exit controls. |

## Migration and SQLite contract

The former standalone binaries map to the current subcommands:

```text
record-codex-session-info ARGS  -> select-codex-session index ARGS
codex-replay-tui ARGS           -> select-codex-session replay ARGS
```

The crate uses `rusqlite 0.40.1` with bundled SQLite. Schema v6 contains the
STRICT tables `index_metadata`, `source_files`, `sessions`, `exec_events`, and
`message_events`, plus a contentless-delete FTS5 index. Source, session, event,
and message keys remain stable across ordinary incremental updates; rebuilds,
renames, root changes, and legacy migrations may assign new keys.

All writes validate foreign keys and SQLite integrity inside one immediate
transaction. A dirty or inconsistent FTS index is rebuilt without replacing
canonical session keys. `--no-refresh` requires schema v6. An older index is
migrated by a normal refresh; an unknown schema requires `index --rebuild`,
and a newer schema is never overwritten.

Replay timeline rows show the event timestamp in UTC when the record provides one.
