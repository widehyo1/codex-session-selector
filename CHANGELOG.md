# Changelog

## 0.3.1 - Unreleased

- Extract the first user message from Codex CLI v0.98.0+ `response_item`
  records (`payload.type = "message"`, `role = "user"`), in addition to the
  legacy `event_msg` `user_message` format.
- Keep those sessions visible under the selector's default non-empty-message
  filter after their next index refresh.
