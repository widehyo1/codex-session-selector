# Changelog

## 0.3.5

- Show sessions by file modification time, with column sorting, filters, and a session details view.
- Search replay entries and navigate highlighted matches; display event timestamps.
- Copy resume commands with the session working directory.

## 0.3.3

- Select the first verified user request rather than automatic `AGENTS.md` or
  environment instructions in newer session logs.
- Normal indexing upgrades schema-v5 indexes and reparses stable sources to
  repair stored first-message summaries.

## 0.3.2

- Prefix selector rows with `[MAIN]` or `[SUB]` when `--include-subsessions`
  is active.

## 0.3.1

- Extract the first user message from Codex CLI v0.98.0+ `response_item`
  records (`payload.type = "message"`, `role = "user"`), in addition to the
  legacy `event_msg` `user_message` format.
- Keep those sessions visible under the selector's default non-empty-message
  filter after their next index refresh.
- Skip an initial `<environment_context>` message so session summaries show the
  first actual user request; schema v5 refreshes existing summaries.
