# First Message의 실제 사용자 입력 선택 계획

## 1. 문서 상태와 목표 버전

- 상태: 구현 준비 완료
- 대상 package version: `0.3.3`
- 시작 baseline: `0.3.2`, SQLite schema v5
- 목표 schema: v6
- production code는 이 계획을 승인하기 전 변경하지 않는다.

## 2. 목표와 최종 동작

selector의 `First Message`와 SQLite `sessions.first_message`에는 자동으로 삽입된 `AGENTS.md`, environment, developer instruction이 아니라 사용자가 처음 보낸 요청을 저장한다.

`response_item.payload.type == "message"` 및 `role == "user"`인 최신 로그에서는 `internal_chat_message_metadata_passthrough.content_item_kinds`에 정확히 `"user.text"`가 있는 레코드만 확인된 사용자 입력으로 인정한다. 본문은 `payload.content`에서 `type == "input_text"`인 항목의 `text`를 순서대로 `"\n"`으로 연결해 얻는다.

`event_msg/item_completed`에서 `payload.item.type == "UserMessage"`인 경우에는 `payload.item.content`의 `type == "text"` 항목의 본문을 같은 방식으로 읽는다. 구형 `event_msg/user_message`의 `payload.message`도 계속 지원한다.

확인된 두 최신 표현이 같은 사용자 turn을 중복 기록해도 `first_message`에는 파일에서 먼저 등장한 하나만 선택한다. 이 기능은 first-message 선택에만 적용하며, `message_events`의 content-search 수집 범위 및 SQLite table 구조는 바꾸지 않는다.

## 3. 범위와 비범위

범위:

- first-message 후보의 형식별 판별 및 우선순위
- 자동 instruction이 먼저 있는 최신 JSONL 회귀 테스트
- v5 index의 모든 안정 source 재파싱과 `first_message` 갱신
- 사용자 문서, changelog, 버전 업데이트

비범위:

- `message_events`의 중복 제거 또는 content-search 결과 변경
- 이미 설치된 v0.3.2 binary/DB를 직접 수정하는 도구
- JSONL 전체 스키마의 엄격한 serde model화
- 문자열 접두사/태그로 AGENTS.md나 environment를 식별하는 규칙

업데이트 뒤 사용자는 보통 `select-codex-session index` 한 번으로 v5 DB를 갱신한다. source가 두 번의 안정성 검사 동안 계속 바뀌면 기존 migration 정책대로 실패하고 재시도를 요구한다. `--no-refresh`는 DB를 변경하지 않으므로 갱신 전에는 기존 값을 보여 준다.

## 4. 현재 동작 및 호환성 계약

현재 `parse_session_file_data`는 `normalize_message_record`가 반환한 첫 non-empty user message를 선택하고, `is_environment_context_message`가 `<environment_context>`로 감싼 문자열만 건너뛴다. `session_event::normalize_message_record`는 response item의 role만 확인하므로 `agents_md.instructions`도 user message로 취급한다. `item_completed`는 정규화하지 않는다.

다음은 유지한다.

- invalid JSON line은 warning 후 계속 읽는다.
- session metadata가 없으면 source를 index하지 않는다.
- legacy `event_msg/user_message`만 있는 기존 fixture와 실제 로그는 같은 값을 낸다.
- 빈/공백 본문은 후보가 아니다.
- canonical index의 source/session key 및 normal incremental update의 identity 규칙은 유지한다.

메타데이터가 없고 `item_completed`/legacy 형식도 없는 response-item user message는 호환 fallback으로만 사용한다. 그 본문이 XML처럼 보여도 자동 지침이라고 단정하지 않는다. 이것은 임의의 문자열이 실제 사용자의 요청일 수 있기 때문이다.

## 5. 확정 기술·구조 결정

`src/session_event.rs`에 first-message 전용 분류기를 둔다. 기존 `normalize_message_record`는 replay/content index용 정규화 계약을 보존하고, 자동 instruction을 content 검색에서 제거하려는 별도 기능과 섞지 않는다.

후보의 신뢰도는 다음 순서다. 같은 신뢰도에서는 더 이른 JSONL line을 선택한다.

| 신뢰도 | 형식 | 판별 |
| --- | --- | --- |
| Confirmed | response item | `content_item_kinds`에 `user.text` 포함 |
| Confirmed | item completed | `item.type == UserMessage` |
| Legacy | event message | `payload.type == user_message` |
| Fallback | response item | user role/message이지만 metadata field 자체가 없음 |

metadata field가 존재하지만 `user.text`가 없으면 fallback으로 낮추지 않고 후보에서 제외한다. 즉 `agents_md.instructions`, `environments.environment_context`는 명시적으로 자동 레코드다. `content_item_kinds`의 타입이 array of strings가 아니면 metadata가 존재하는 것으로 간주하여 제외한다.

`item_completed`와 verified response item은 동일 turn의 중복일 수 있지만 event ID가 모든 로그에 보장되지 않는다. first-message에는 둘 중 earliest confirmed candidate만 사용하므로 추가 ID schema나 중복 table을 만들지 않는다.

schema v6는 table DDL 변화가 없는 parser-data migration이다. `SchemaState::FirstMessageV5`를 추가하고 v5 state에서는 `force_all = true`로 scan한다. transaction의 마지막 `set_schema_version`이 `PRAGMA user_version = 6`을 기록한다. 이 선택은 fingerprint가 변하지 않은 잘못된 `first_message`도 갱신하면서 session/source key를 보존한다.

## 6. 대상 파일과 책임

| 파일 | 변경 책임 |
| --- | --- |
| `src/session_event.rs` | 형식별 first-user candidate 판별 및 text extraction |
| `src/lib.rs` | 모든 후보를 수집하고 신뢰도/line 순으로 first message 확정; 옛 문자열 heuristic 제거 |
| `src/indexer/schema.rs` | schema v6와 v5 migration state 인식 |
| `src/indexer.rs` | v5 migration의 forced reparse 및 regression test |
| `README.md`, `MANUAL.md`, `CHANGELOG.md`, `Cargo.toml`, `Cargo.lock` | 0.3.3 및 refresh 안내 |

새 SQLite table, column, trigger, CLI option, dependency는 추가하지 않는다.

## 7. 타입과 함수 시그니처

`src/session_event.rs`에 다음 private-to-crate API를 추가한다.

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FirstUserMessageConfidence {
    Fallback,
    Legacy,
    Confirmed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FirstUserMessageCandidate {
    pub confidence: FirstUserMessageConfidence,
    pub content: String,
}

pub(crate) fn first_user_message_candidate(
    value: &serde_json::Value,
) -> Option<FirstUserMessageCandidate>;
```

`input_text_content(value: &Value) -> String`와 `text_content(value: &Value) -> String`는 이 module의 private helper다. 둘 다 array를 문서 순서대로 순회하고 해당 type/text의 non-empty string만 newline join한다. 다른 JSON 값의 `to_string()` fallback은 하지 않는다.

`src/lib.rs`에는 값 선택만 담당하는 private helper를 둔다.

```rust
fn prefer_first_user_message(
    current: Option<(usize, FirstUserMessageCandidate)>,
    line: usize,
    next: FirstUserMessageCandidate,
) -> Option<(usize, FirstUserMessageCandidate)>;
```

`next.confidence > current.confidence`일 때 교체하고, 같으면 더 작은 `line`을 보존한다. empty content는 caller에서 helper 호출 전에 버린다.

## 8. 흐름과 알고리즘

`parse_session_file_data(path, include_exec)`의 line loop는 `first_message` string 대신 `best_first_user_message: Option<(usize, FirstUserMessageCandidate)>`를 소유한다.

```rust
for (line_number, line) in reader.lines().enumerate() {
    let value = parse_or_warn_and_continue(line)?;
    collect_session_meta_once(&value, &mut meta);

    if let Some(candidate) = first_user_message_candidate(&value)
        && !candidate.content.trim().is_empty()
    {
        best = prefer_first_user_message(best, line_number, candidate);
    }

    if include_exec {
        collect_exec_event(...);
        if let Some(message) = normalize_message_record(&value) {
            message_events.push(MessageEvent { ... });
        }
    }
}

row.first_message = best.map(|(_, candidate)| candidate.content).unwrap_or_default();
```

`include_exec == false`여도 첫 candidate 발견 시 loop를 끝내지 않는다. 뒤 line의 confirmed/legacy candidate가 앞선 fallback을 대체할 수 있기 때문이다. 이 parser는 first message와 session metadata만 필요한 public call에서도 파일 전체를 읽는다.

분류기 pseudocode:

```rust
match (record.type, payload.type) {
    ("response_item", "message") if payload.role == "user" => {
        let content = input_text_content(&payload["content"]);
        match payload.pointer("/internal_chat_message_metadata_passthrough/content_item_kinds") {
            Some(Value::Array(kinds)) if kinds.iter().any(|v| v.as_str() == Some("user.text")) => confirmed(content),
            Some(_) => None,
            None => fallback(content),
        }
    }
    ("event_msg", "item_completed")
        if payload.pointer("/item/type").and_then(Value::as_str) == Some("UserMessage") => {
            confirmed(text_content(&payload["item"]["content"]))
        }
    ("event_msg", "user_message") => legacy(payload["message"].as_str()?.to_owned()),
    _ => None,
}
```

`item_completed` text extraction accepts only an array; missing or malformed content yields no candidate.

## 9. 오류 처리, lifecycle, migration

Malformed candidate metadata is non-fatal and yields no candidate for that line. It must not turn into rendered JSON text. Existing JSON parse I/O errors retain their current behavior.

In `build_index`, detect v5 before loading the scan plan, set `force_all` for it, and retain the existing migration guard: an unstable source aborts the entire v5-to-v6 migration before any SQLite write. `apply_incremental` reparses each stable source and updates only rows whose parsed `SessionRow` differs; source/session keys stay unchanged. FTS synchronization follows existing session update handling. The immediate transaction either updates every stable source plus `user_version = 6`, or rolls back all changes.

## 10. 구현 순서

1. Add parser unit tests described below; run the focused tests to establish the old failure.
2. Implement candidate types/extractors and selection; remove `is_environment_context_message`. Run `cargo test first_user_message` and the full library test suite.
3. Raise the schema version to 6, add `FirstMessageV5`, and force v5 reparse. Add the DB migration regression test, then run indexer tests.
4. Update version/changelog/docs. Build the release binary and run an isolated install/index smoke test against the new fixture.

Each phase is green before its commit; tests and production code from one phase are committed together. No red commit is made.

## 11. Tests

In `src/session_event.rs` unit tests:

- `response_item_user_text_is_confirmed`: input has `user.text` and multiple `input_text` contents; assert `Confirmed` and exact newline-joined text.
- `response_item_instruction_metadata_is_not_a_candidate`: input has only `agents_md.instructions` and `environments.environment_context`; assert `None` even when its body resembles a question.
- `item_completed_user_message_is_confirmed`: `item.type = UserMessage` with text content; assert exact content.
- `response_item_without_metadata_is_fallback`: preserves 0.3.1-style response records.
- malformed metadata/content arrays yield `None`, never serialized JSON.

In `src/lib.rs` unit tests:

- `parse_session_file_prefers_user_text_over_preceding_agents_instructions`: fixture order is session meta, auto response with AGENTS metadata, verified response with `user.text`, then matching item-completed event. Assert exact actual request and no instruction substring.
- `parse_session_file_uses_item_completed_when_no_response_item_exists`: assert UserMessage text.
- `parse_session_file_prefers_legacy_user_message_over_unmarked_response_fallback`: assert legacy message, proving fallback cannot lock the loop early.
- `parse_session_file_keeps_unmarked_xml_like_user_request_as_fallback`: assert an unmarked `<environment_context>...` text survives if it is the only input; this is the negative test for string-prefix classification.
- retain/adjust the existing response-item compatibility test and assert whitespace-only content remains absent.

In `src/indexer.rs`:

- `schema_v5_reparses_unchanged_sources_for_first_user_message_metadata`: build an index from the AGENTS-before-user fixture, overwrite its stored first message with the instruction, set `PRAGMA user_version = 5`, refresh without touching JSONL, then assert one parsed source, same `source_key` and `session_key`, actual request in `sessions.first_message`, and version 6.

Run:

```bash
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets --all-features
cargo build --release
git diff --check
```

Manual smoke test: copy the described real rollout JSONL to a disposable sessions root, execute `target/release/select-codex-session index --sessions-root ROOT --output DB --rebuild`, query `SELECT first_message FROM sessions`, and confirm it is `python source parsing 후 evaluation 하는 주요 코드 위치 알려줘`. Then set that DB to schema v5 with the old stored instruction, rerun `index` without `--rebuild`, and confirm the value changes while the session key does not.

## 12. Package 및 문서 변경

Set `Cargo.toml`/`Cargo.lock` version to `0.3.3`. Add an `Unreleased`/`0.3.3` changelog entry that states automatic `AGENTS.md` instructions no longer replace first user requests and that existing v5 indexes refresh on next normal indexing. Replace README's v0.3.2/schema-v5 migration note with v0.3.3/schema-v6 wording. Add the same operational instruction to MANUAL's Index section: normal `index` migrates v5; `--no-refresh` does not.

## 13. 완료 조건과 후속 경계

Complete when the exact AGENTS-before-user fixture selects the actual request, v5 refresh repairs an unchanged source transactionally, old legacy/metadata-less formats remain readable, and every quality gate passes. The implementation must not add heuristic instruction text matching, message-event deduplication, new database schema objects, or a reindex CLI flag. Those belong to separate changes if later requested.

