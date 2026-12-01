//! Tests: manifest_build.

use super::*;
use everruns_core::host::TurnBackend;

use super::tests_support::*;
use crate::domains::harnesses::record::ConversationStarter;

#[test]
fn manifest_lets_people_message_the_app() {
    // Without the messages tab Slack shows "Sending messages to this app has
    // been turned off", so a one-click app could only be reached by @mention.
    for agent_surface in [false, true] {
        let yaml = build_manifest_yaml(
            "Bot",
            "Bot",
            None,
            "https://example.com/events",
            "https://example.com/interactivity",
            "https://example.com/callback",
            agent_surface,
            &[],
        );
        let manifest: serde_json::Value = serde_saphyr::from_str(&yaml).unwrap();
        let home = &manifest["features"]["app_home"];
        assert_eq!(home["messages_tab_enabled"], true, "{yaml}");
        assert_eq!(home["messages_tab_read_only_enabled"], false);
        assert_eq!(home["home_tab_enabled"], false);
    }
}

/// Every manifest we can generate must stay inside Slack's limits, whatever
/// the agent is called or says about itself. Slack refuses an out-of-range
/// field with a bare `invalid_manifest`, so this is the only place an
/// oversized field is caught before a person presses Add to Slack.
#[test]
fn worst_case_agents_still_produce_a_manifest_within_slack_limits() {
    let long_ascii = "Watches agent frameworks for features worth adopting. ".repeat(100);
    let long_cyrillic = "Тримає розпорядок дня дітей і відповідає в Slack. ".repeat(100);
    let tricky = "Quotes \"here\", a backslash \\, a tab\tand\nnew lines: ok? — yes # no";
    let names = [
        "a".to_string(),
        "Ecosystem Watch".to_string(),
        "Дуже довга назва агента, що не влазить у ліміт Slack".to_string(),
        "x".repeat(200),
    ];
    let descriptions = [
        None,
        Some(""),
        Some("Answers questions"),
        Some(long_ascii.as_str()),
        Some(long_cyrillic.as_str()),
        Some(tricky),
    ];
    let starters: Vec<ConversationStarter> = (0..8)
        .map(|i| ConversationStarter {
            icon: None,
            text: format!(
                "Starter {i}: {}",
                "a long prompt that keeps going ".repeat(20)
            ),
        })
        .collect();

    for name in &names {
        for description in descriptions {
            for agent_surface in [false, true] {
                let yaml = build_manifest_yaml(
                    name,
                    &truncate_display_name(name),
                    description,
                    "https://example.com/events",
                    "https://example.com/interactivity",
                    "https://example.com/callback",
                    agent_surface,
                    &starters,
                );
                let case =
                    format!("name={name:?} description={description:?} surface={agent_surface}");
                let manifest: serde_json::Value = serde_saphyr::from_str(&yaml)
                    .unwrap_or_else(|error| panic!("{case}: invalid YAML: {error}\n{yaml}"));
                let text = |pointer: &str| {
                    manifest
                        .pointer(pointer)
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_else(|| panic!("{case}: missing {pointer}"))
                        .to_string()
                };
                let chars = |s: &str| s.chars().count();

                let app_name = text("/display_information/name");
                assert!(
                    !app_name.is_empty()
                        && chars(&app_name) <= SLACK_APP_NAME_MAX
                        && app_name == build_app_name(&app_name),
                    "{case}: name {app_name:?}"
                );
                let short = text("/display_information/description");
                assert!(
                    short.len() <= SLACK_SHORT_DESC_MAX_BYTES,
                    "{case}: description {short:?}"
                );
                let long = text("/display_information/long_description");
                assert!(
                    chars(&long) >= SLACK_LONG_DESC_MIN && long.len() <= SLACK_LONG_DESC_MAX_BYTES,
                    "{case}: long_description is {} bytes",
                    long.len()
                );
                let bot = text("/features/bot_user/display_name");
                assert!(
                    !bot.is_empty() && bot.len() <= 80,
                    "{case}: display_name {bot:?}"
                );
                if !name.is_ascii() {
                    assert_eq!(bot, "Everruns agent", "{case}");
                }

                if agent_surface {
                    let agent = text("/features/agent_view/agent_description");
                    assert!(
                        agent.len() <= SLACK_AGENT_DESC_MAX_BYTES,
                        "{case}: agent_description"
                    );
                    let prompts = manifest
                        .pointer("/features/agent_view/suggested_prompts")
                        .and_then(serde_json::Value::as_array)
                        .unwrap_or_else(|| panic!("{case}: suggested_prompts"));
                    assert!(
                        prompts.len() <= SLACK_SUGGESTED_PROMPT_MAX,
                        "{case}: prompts"
                    );
                    for prompt in prompts {
                        let title = prompt["title"].as_str().unwrap_or_default();
                        assert!(
                            chars(title) <= SLACK_SUGGESTED_PROMPT_TITLE_MAX,
                            "{case}: prompt title {title:?}"
                        );
                    }
                } else {
                    assert!(manifest.pointer("/features/agent_view").is_none(), "{case}");
                }
            }
        }
    }
}

#[test]
fn short_description_fits_slack_byte_limit() {
    let ukrainian = "Тримає розпорядок дня дітей (скрін тайм, чергування з посуду), публікує його на stend.sh, надсилає картки у Visti, відповідає в Slack.";
    let short = build_short_description("kids-duties", Some(ukrainian));
    assert!(
        short.len() <= SLACK_SHORT_DESC_MAX_BYTES,
        "{} bytes",
        short.len()
    );
    assert!(ukrainian.starts_with(short.trim_end_matches('…')));
    let ascii = "x".repeat(200);
    assert!(build_short_description("a", Some(&ascii)).len() <= SLACK_SHORT_DESC_MAX_BYTES);
    // The description that Slack refused in production: 141 ASCII bytes. Cut
    // to 140 it still failed, so it must now end well short of that.
    let refused = "Daily watch of agent frameworks (Vercel AI SDK, LangGraph, DeepAgents, PydanticAI and more) for features worth adopting in Everruns or Yolop.";
    let short = build_short_description("Ecosystem Watch", Some(refused));
    assert!(short.len() <= SLACK_SHORT_DESC_MAX_BYTES, "{short}");
    assert!(short.ends_with('…') && !short.ends_with(" …"), "{short}");
    assert!(refused.starts_with(short.trim_end_matches('…')), "{short}");
    // Short descriptions pass through untouched.
    assert_eq!(
        build_short_description("a", Some("Answers questions")),
        "Answers questions"
    );
    assert_eq!(truncate_bytes("ab", 10), "ab");
    assert_eq!(truncate_bytes("аб", 3), "а");
}

#[async_trait::async_trait]
impl TurnBackend for NoopRunner {
    async fn start_turn(
        &self,
        request: everruns_core::host::TurnRequest,
    ) -> everruns_contracts::error::Result<everruns_core::host::TurnTicket> {
        // The server drops its tickets; this one never resolves.
        Ok(everruns_core::host::TurnTicket::new(
            request.session_id,
            request.turn_id,
            std::future::pending(),
        ))
    }

    async fn cancel(
        &self,
        _session_id: everruns_contracts::typed_id::SessionId,
    ) -> everruns_contracts::error::Result<bool> {
        Ok(false)
    }

    async fn is_running(&self, _session_id: everruns_contracts::typed_id::SessionId) -> bool {
        false
    }

    async fn active_count(&self) -> usize {
        0
    }
}

// ==========================================
// WireMock integration tests — Slack API
// ==========================================

mod wiremock_tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, ResponseTemplate};

    // ------------------------------------------
    // resolve_slack_user_name — success paths
    // ------------------------------------------

    #[tokio::test]
    async fn test_resolve_user_name_display_name() {
        let mock_server = crate::channels::slack::events::tests_support::mock_provider().await;

        Mock::given(method("GET"))
            .and(path("/users.info"))
            .and(header("Authorization", "Bearer xoxb-test-token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "ok": true,
                "user": {
                    "id": "U123",
                    "name": "alice",
                    "real_name": "Alice Smith",
                    "profile": {
                        "display_name": "Alice S."
                    }
                }
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let cache: SlackUserCache = new_slack_user_cache();
        let result =
            resolve_slack_user_name_base(&mock_server.uri(), &cache, "xoxb-test-token", "U123")
                .await;

        assert_eq!(result, Some("Alice S.".to_string()));

        // Verify it was cached
        let cached = cache.get(&crate::channels::slack::provider::cache_key(
            &mock_server.uri(),
            "xoxb-test-token",
            "U123",
        ));
        assert_eq!(cached, Some(Some("Alice S.".to_string())));
    }

    #[tokio::test]
    async fn test_resolve_user_name_fallback_to_real_name() {
        let mock_server = crate::channels::slack::events::tests_support::mock_provider().await;

        Mock::given(method("GET"))
            .and(path("/users.info"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "ok": true,
                "user": {
                    "id": "U123",
                    "name": "alice",
                    "real_name": "Alice Smith",
                    "profile": {
                        "display_name": ""
                    }
                }
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let cache: SlackUserCache = new_slack_user_cache();
        let result =
            resolve_slack_user_name_base(&mock_server.uri(), &cache, "xoxb-test-token", "U123")
                .await;

        // Empty display_name → falls back to real_name
        assert_eq!(result, Some("Alice Smith".to_string()));
    }

    #[tokio::test]
    async fn test_resolve_user_name_fallback_to_name() {
        let mock_server = crate::channels::slack::events::tests_support::mock_provider().await;

        Mock::given(method("GET"))
            .and(path("/users.info"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "ok": true,
                "user": {
                    "id": "U123",
                    "name": "alice",
                    "profile": {
                        "display_name": ""
                    }
                }
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let cache: SlackUserCache = new_slack_user_cache();
        let result =
            resolve_slack_user_name_base(&mock_server.uri(), &cache, "xoxb-test-token", "U123")
                .await;

        // No real_name → falls back to name
        assert_eq!(result, Some("alice".to_string()));
    }

    #[tokio::test]
    async fn test_resolve_user_name_no_profile() {
        let mock_server = crate::channels::slack::events::tests_support::mock_provider().await;

        Mock::given(method("GET"))
            .and(path("/users.info"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "ok": true,
                "user": {
                    "id": "U123",
                    "name": "alice"
                }
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let cache: SlackUserCache = new_slack_user_cache();
        let result =
            resolve_slack_user_name_base(&mock_server.uri(), &cache, "xoxb-test-token", "U123")
                .await;

        // No profile → falls back to name
        assert_eq!(result, Some("alice".to_string()));
    }

    // ------------------------------------------
    // resolve_slack_user_name — cache behavior
    // ------------------------------------------

    #[tokio::test]
    async fn test_resolve_user_name_uses_cache() {
        let mock_server = crate::channels::slack::events::tests_support::mock_provider().await;

        // No mock mounted — any actual HTTP call would fail
        let cache: SlackUserCache = new_slack_user_cache();
        cache.insert(
            crate::channels::slack::provider::cache_key(
                &mock_server.uri(),
                "xoxb-test-token",
                "U123",
            ),
            Some("Cached Alice".to_string()),
        );

        let result =
            resolve_slack_user_name_base(&mock_server.uri(), &cache, "xoxb-test-token", "U123")
                .await;

        assert_eq!(result, Some("Cached Alice".to_string()));
        // No HTTP call made (mock server received 0 requests)
    }

    #[test]
    fn test_slack_user_cache_is_bounded() {
        let cache: SlackUserCache = new_slack_user_cache();
        let inserts = (SLACK_USER_CACHE_MAX_ENTRIES as usize) + 5_000;
        for index in 0..inserts {
            cache.insert(format!("U{index}"), Some(format!("user-{index}")));
        }

        assert!(cache.entry_count() <= SLACK_USER_CACHE_MAX_ENTRIES);
    }

    #[tokio::test]
    async fn test_resolve_user_name_cached_none_skips_api() {
        let mock_server = crate::channels::slack::events::tests_support::mock_provider().await;

        // Cache a None (permanent failure like missing_scope)
        let cache: SlackUserCache = new_slack_user_cache();
        cache.insert(
            crate::channels::slack::provider::cache_key(
                &mock_server.uri(),
                "xoxb-test-token",
                "U123",
            ),
            None,
        );

        let result =
            resolve_slack_user_name_base(&mock_server.uri(), &cache, "xoxb-test-token", "U123")
                .await;

        assert_eq!(result, None);
    }

    // ------------------------------------------
    // resolve_slack_user_name — error paths
    // ------------------------------------------

    #[tokio::test]
    async fn test_resolve_user_name_missing_scope_cached() {
        let mock_server = crate::channels::slack::events::tests_support::mock_provider().await;

        Mock::given(method("GET"))
            .and(path("/users.info"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "ok": false,
                "error": "missing_scope"
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let cache: SlackUserCache = new_slack_user_cache();
        let result =
            resolve_slack_user_name_base(&mock_server.uri(), &cache, "xoxb-test-token", "U123")
                .await;

        assert_eq!(result, None);

        // Permanent error should be cached as None
        let cached = cache.get(&crate::channels::slack::provider::cache_key(
            &mock_server.uri(),
            "xoxb-test-token",
            "U123",
        ));
        assert_eq!(cached, Some(None));
    }

    #[tokio::test]
    async fn test_resolve_user_name_invalid_auth_cached() {
        let mock_server = crate::channels::slack::events::tests_support::mock_provider().await;

        Mock::given(method("GET"))
            .and(path("/users.info"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "ok": false,
                "error": "invalid_auth"
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let cache: SlackUserCache = new_slack_user_cache();
        let result =
            resolve_slack_user_name_base(&mock_server.uri(), &cache, "xoxb-bad-token", "U123")
                .await;

        assert_eq!(result, None);
        assert_eq!(
            cache.get(&crate::channels::slack::provider::cache_key(
                &mock_server.uri(),
                "xoxb-bad-token",
                "U123"
            )),
            Some(None)
        );
    }

    #[tokio::test]
    async fn test_resolve_user_name_transient_error_not_cached() {
        let mock_server = crate::channels::slack::events::tests_support::mock_provider().await;

        // Transient error (e.g. internal_error) should NOT be cached
        Mock::given(method("GET"))
            .and(path("/users.info"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "ok": false,
                "error": "internal_error"
            })))
            .expect(1)
            .mount(&mock_server)
            .await;

        let cache: SlackUserCache = new_slack_user_cache();
        let result =
            resolve_slack_user_name_base(&mock_server.uri(), &cache, "xoxb-test-token", "U123")
                .await;

        assert_eq!(result, None);

        // Transient error should NOT be cached (allow retry)
        assert!(
            cache
                .get(&crate::channels::slack::provider::cache_key(
                    &mock_server.uri(),
                    "xoxb-test-token",
                    "U123"
                ))
                .is_none()
        );
    }

    #[tokio::test]
    async fn test_resolve_user_name_malformed_json() {
        let mock_server = crate::channels::slack::events::tests_support::mock_provider().await;

        Mock::given(method("GET"))
            .and(path("/users.info"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
            .expect(1)
            .mount(&mock_server)
            .await;

        let cache: SlackUserCache = new_slack_user_cache();
        let result =
            resolve_slack_user_name_base(&mock_server.uri(), &cache, "xoxb-test-token", "U123")
                .await;

        assert_eq!(result, None);
        // Parse failure is transient — not cached
        assert!(
            cache
                .get(&crate::channels::slack::provider::cache_key(
                    &mock_server.uri(),
                    "xoxb-test-token",
                    "U123"
                ))
                .is_none()
        );
    }

    // ------------------------------------------
    // post_to_slack via slack_delivery module
    // ------------------------------------------

    // ------------------------------------------
    // fetch_thread_replies — pagination (EVE-969)
    // ------------------------------------------

    /// Build a conversations.replies page of `count` messages.
    fn replies_page(start: usize, count: usize, next_cursor: Option<&str>) -> serde_json::Value {
        let messages: Vec<serde_json::Value> = (start..start + count)
            .map(|i| {
                serde_json::json!({
                    "user": "U123",
                    "text": format!("message {}", i),
                    "ts": format!("{}.000000", 1000 + i),
                })
            })
            .collect();
        let mut body = serde_json::json!({ "ok": true, "messages": messages });
        if let Some(cursor) = next_cursor {
            body["response_metadata"] = serde_json::json!({ "next_cursor": cursor });
        }
        body
    }

    /// The bug: a thread longer than one page was silently cut to 100.
    /// 250 messages must arrive whole, which requires following two cursors.
    #[tokio::test]
    async fn test_fetch_thread_replies_follows_cursor_to_end_of_thread() {
        let mock_server = crate::channels::slack::events::tests_support::mock_provider().await;

        Mock::given(method("GET"))
            .and(path("/conversations.replies"))
            .and(|request: &wiremock::Request| {
                !request.url.query_pairs().any(|(key, _)| key == "cursor")
            })
            .respond_with(ResponseTemplate::new(200).set_body_json(replies_page(
                0,
                100,
                Some("c1"),
            )))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/conversations.replies"))
            .and(wiremock::matchers::query_param("cursor", "c1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(replies_page(
                100,
                100,
                Some("c2"),
            )))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/conversations.replies"))
            .and(wiremock::matchers::query_param("cursor", "c2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(replies_page(200, 50, None)))
            .mount(&mock_server)
            .await;

        let backfill =
            fetch_thread_replies_base(&mock_server.uri(), "xoxb-test-token", "C123", "1000.000000")
                .await;

        assert_eq!(
            backfill.messages.len(),
            250,
            "whole thread must be returned"
        );
        assert!(backfill.exhausted);
        assert_eq!(backfill.omitted_older, 0);
        assert!(!backfill.is_truncated());
        // Chronological order preserved across page boundaries.
        assert_eq!(backfill.messages[0].text.as_deref(), Some("message 0"));
        assert_eq!(backfill.messages[249].text.as_deref(), Some("message 249"));
    }

    #[tokio::test]
    async fn native_history_retains_subtype_policy_after_actorless_entries() {
        let server = crate::channels::slack::events::tests_support::mock_provider().await;
        Mock::given(method("GET"))
            .and(path("/conversations.replies"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "ok":true,"messages":[
                    {"subtype":"tombstone","ts":"1.0","text":"deleted"},
                    {"user":"U1","subtype":"channel_join","ts":"2.0","text":"joined"},
                    {"user":"U1","subtype":"file_share","ts":"3.0","text":"attached file"},
                    {"user":"U1","ts":"4.0","text":"human reply"},
                    {"bot_id":"B1","subtype":"bot_message","ts":"5.0","text":"bot reply"}
                ]
            })))
            .expect(1)
            .mount(&server)
            .await;
        let backfill =
            fetch_thread_replies_base(&server.uri(), "xoxb-test-token", "C123", "1.0").await;
        assert!(backfill.exhausted);
        assert_eq!(backfill.messages.len(), 4);
        assert_eq!(
            backfill.messages[0].subtype.as_deref(),
            Some("channel_join")
        );
        assert_eq!(backfill.messages[1].subtype.as_deref(), Some("file_share"));
        let admitted = backfill
            .messages
            .iter()
            .filter(|reply| {
                !crate::channels::slack::events::thread::should_skip_thread_reply(reply, None)
            })
            .map(|reply| reply.text.as_deref().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(admitted, ["human reply"]);
    }

    /// An empty cursor string is Slack's "no more pages", not a page to fetch.
    #[tokio::test]
    async fn test_fetch_thread_replies_treats_empty_cursor_as_end() {
        let mock_server = crate::channels::slack::events::tests_support::mock_provider().await;

        Mock::given(method("GET"))
            .and(path("/conversations.replies"))
            .respond_with(ResponseTemplate::new(200).set_body_json(replies_page(0, 100, Some(""))))
            .expect(1)
            .mount(&mock_server)
            .await;

        let backfill =
            fetch_thread_replies_base(&mock_server.uri(), "xoxb-test-token", "C123", "1000.000000")
                .await;

        assert_eq!(backfill.messages.len(), 100);
        assert!(backfill.exhausted);
    }

    /// Past the cap the newest messages are kept and the drop is counted,
    /// so the notice can say how much is missing instead of guessing.
    #[tokio::test]
    async fn test_fetch_thread_replies_caps_and_keeps_newest() {
        let mock_server = crate::channels::slack::events::tests_support::mock_provider().await;
        let total_pages = (THREAD_BACKFILL_MAX_MESSAGES / 100) + 2; // 7 pages = 700 messages

        for page in 0..total_pages {
            let cursor_in = if page == 0 {
                None
            } else {
                Some(format!("c{}", page))
            };
            let cursor_out = if page + 1 == total_pages {
                None
            } else {
                Some(format!("c{}", page + 1))
            };
            let body = replies_page(page * 100, 100, cursor_out.as_deref());
            let mut mock = Mock::given(method("GET")).and(path("/conversations.replies"));
            mock = match cursor_in {
                Some(ref c) => mock.and(wiremock::matchers::query_param("cursor", c)),
                None => mock.and(|request: &wiremock::Request| {
                    !request.url.query_pairs().any(|(key, _)| key == "cursor")
                }),
            };
            mock.respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&mock_server)
                .await;
        }

        let backfill =
            fetch_thread_replies_base(&mock_server.uri(), "xoxb-test-token", "C123", "1000.000000")
                .await;

        let fetched = total_pages * 100;
        assert_eq!(backfill.messages.len(), THREAD_BACKFILL_MAX_MESSAGES);
        assert_eq!(
            backfill.omitted_older,
            fetched - THREAD_BACKFILL_MAX_MESSAGES
        );
        assert!(backfill.exhausted);
        assert!(backfill.is_truncated());
        // The tail is what survives: the newest message is still present.
        assert_eq!(
            backfill.messages.last().unwrap().text.as_deref(),
            Some(format!("message {}", fetched - 1).as_str())
        );
    }

    /// A cursor that never terminates must not page forever.
    #[tokio::test]
    async fn test_fetch_thread_replies_stops_at_page_cap() {
        let mock_server = crate::channels::slack::events::tests_support::mock_provider().await;

        // Every page hands back a fresh cursor, so only the cap ends this.
        Mock::given(method("GET"))
            .and(path("/conversations.replies"))
            .respond_with(ResponseTemplate::new(200).set_body_json(replies_page(
                0,
                100,
                Some("always"),
            )))
            .expect(THREAD_BACKFILL_MAX_PAGES as u64)
            .mount(&mock_server)
            .await;

        let backfill =
            fetch_thread_replies_base(&mock_server.uri(), "xoxb-test-token", "C123", "1000.000000")
                .await;

        assert!(!backfill.exhausted, "page cap must be reported, not hidden");
        assert!(backfill.is_truncated());
        assert_eq!(backfill.messages.len(), THREAD_BACKFILL_MAX_MESSAGES);
    }

    /// A mid-thread failure keeps the pages already read rather than
    /// throwing away history the agent could still use.
    #[tokio::test]
    async fn test_fetch_thread_replies_keeps_earlier_pages_on_later_error() {
        let mock_server = crate::channels::slack::events::tests_support::mock_provider().await;

        Mock::given(method("GET"))
            .and(path("/conversations.replies"))
            .and(|request: &wiremock::Request| {
                !request.url.query_pairs().any(|(key, _)| key == "cursor")
            })
            .respond_with(ResponseTemplate::new(200).set_body_json(replies_page(
                0,
                100,
                Some("c1"),
            )))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/conversations.replies"))
            .and(wiremock::matchers::query_param("cursor", "c1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "ok": false,
                "error": "ratelimited"
            })))
            .mount(&mock_server)
            .await;

        let backfill =
            fetch_thread_replies_base(&mock_server.uri(), "xoxb-test-token", "C123", "1000.000000")
                .await;

        assert_eq!(backfill.messages.len(), 100);
        assert!(
            !backfill.exhausted,
            "partial history must read as truncated"
        );
        assert!(backfill.is_truncated());
    }

    /// A first-page error still degrades to "no history", as before.
    #[tokio::test]
    async fn test_fetch_thread_replies_empty_on_first_page_error() {
        let mock_server = crate::channels::slack::events::tests_support::mock_provider().await;

        Mock::given(method("GET"))
            .and(path("/conversations.replies"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "ok": false,
                "error": "missing_scope"
            })))
            .mount(&mock_server)
            .await;

        let backfill =
            fetch_thread_replies_base(&mock_server.uri(), "xoxb-test-token", "C123", "1000.000000")
                .await;

        assert!(backfill.messages.is_empty());
        // Nothing was dropped, so nothing to warn the agent about.
        assert!(backfill.exhausted);
        assert!(!backfill.is_truncated());
    }

    /// The notice must name the omitted count when we know it, and admit
    /// uncertainty when the page cap means we do not.
    #[test]
    fn test_truncation_notice_distinguishes_known_and_unknown_loss() {
        let capped = ThreadBackfill {
            messages: vec![],
            omitted_older: 312,
            exhausted: true,
        };
        let notice = truncation_notice(&capped);
        assert!(
            notice.contains("312 earlier messages were omitted"),
            "{notice}"
        );

        let unbounded = ThreadBackfill {
            messages: vec![],
            omitted_older: 0,
            exhausted: false,
        };
        let notice = truncation_notice(&unbounded);
        assert!(
            notice.contains("more recent messages may be missing"),
            "{notice}"
        );
    }
}
