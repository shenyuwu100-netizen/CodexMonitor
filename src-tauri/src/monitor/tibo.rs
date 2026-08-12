use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::DateTime;
use serde::Deserialize;

use super::types::{DataState, MonitorSectionState, TiboIntel, TiboPost, TiboSignal};

const FEED_URL: &str = "https://codex-reset.com/api/feed";
const EXPECTED_HANDLE: &str = "thsottiaux";
const EXPECTED_AUTHOR_URL: &str = "https://x.com/thsottiaux";
const SOURCE: &str = "codex-reset-feed+x-oembed";
const POLL_INTERVAL_MINS: u32 = 120;
const RESPONSE_LIMIT_BYTES: usize = 1024 * 1024;
const MAX_FEED_POSTS: usize = 256;
const MAX_POST_TEXT_CHARS: usize = 4096;
const OUTPUT_TEXT_CHARS: usize = 360;
const RECENT_WINDOW_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const FUTURE_SKEW_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, Deserialize)]
struct Feed {
    version: u32,
    fetched_at: String,
    stale: bool,
    profile: FeedProfile,
    tweets: Vec<FeedPost>,
}

#[derive(Debug, Deserialize)]
struct FeedProfile {
    handle: String,
}

#[derive(Debug, Deserialize)]
struct FeedPost {
    id: String,
    url: String,
    text: String,
    at: String,
}

#[derive(Debug, Deserialize)]
struct OembedResponse {
    author_url: String,
    html: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    post: TiboPost,
    comparison_text: String,
}

enum PublicEndpoint<'a> {
    Feed,
    Oembed { id: &'a str },
}

/// Fetches only public metadata. The HTTP client is compiled without cookie support and
/// sends neither credentials nor authorization headers.
pub(crate) fn fetch_tibo_intel() -> Result<TiboIntel, String> {
    let now = now_ms();
    let agent = public_agent();
    let feed_bytes = get_json(&agent, PublicEndpoint::Feed)?;
    let feed: Feed =
        serde_json::from_slice(&feed_bytes).map_err(|_| "社区提示源格式无效".to_string())?;
    let (recent_posts_scanned, candidates) = candidates_from_feed(feed, now)?;
    let selected = select_candidates(candidates);

    let had_candidates = !selected.is_empty();
    let mut verified = Vec::with_capacity(selected.len());
    for candidate in selected {
        if let Some((official_text, signal)) =
            verify_candidate(&agent, &candidate.post.id, &candidate.comparison_text)?
        {
            verified.push(TiboPost {
                text: official_text,
                signal,
                ..candidate.post
            });
        }
    }

    Ok(intel_from_verified(
        verified,
        recent_posts_scanned,
        had_candidates,
        now,
    ))
}

fn public_agent() -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(8)))
        .https_only(true)
        // Both endpoints are fixed. Refusing redirects also prevents a trusted host from
        // becoming an open route to an unrelated HTTPS origin.
        .max_redirects(0)
        .proxy(None)
        .user_agent("Codex-Realtime-Monitor/1.0 public-intel")
        .accept("application/json")
        .build();
    ureq::Agent::new_with_config(config)
}

fn get_json(agent: &ureq::Agent, endpoint: PublicEndpoint<'_>) -> Result<Vec<u8>, String> {
    let (url, error) = match endpoint {
        PublicEndpoint::Feed => (FEED_URL.to_string(), "社区提示源暂时不可用"),
        PublicEndpoint::Oembed { id } => (
            format!(
                "https://publish.x.com/oembed?url=https%3A%2F%2Fx.com%2Fthsottiaux%2Fstatus%2F{id}&omit_script=true&dnt=true"
            ),
            "X 官方公开校验暂时不可用",
        ),
    };
    let mut response = agent.get(url).call().map_err(|_| error.to_string())?;
    if response.status().as_u16() != 200 {
        return Err(error.to_string());
    }
    let is_json = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().starts_with("application/json"));
    if !is_json {
        return Err("公开数据源返回了非 JSON 内容".to_string());
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit((RESPONSE_LIMIT_BYTES + 1) as u64)
        .read_to_vec()
        .map_err(|_| error.to_string())?;
    if bytes.len() > RESPONSE_LIMIT_BYTES {
        return Err("公开数据源响应过大".to_string());
    }
    Ok(bytes)
}

fn candidates_from_feed(feed: Feed, now: i64) -> Result<(usize, Vec<Candidate>), String> {
    if feed.version != 1
        || feed.stale
        || feed.profile.handle != EXPECTED_HANDLE
        || feed.tweets.len() > MAX_FEED_POSTS
    {
        return Err("社区提示源身份或版本无效".to_string());
    }
    let fetched_at = DateTime::parse_from_rfc3339(&feed.fetched_at)
        .map_err(|_| "社区提示源时间无效".to_string())?
        .timestamp_millis();
    if fetched_at > now.saturating_add(FUTURE_SKEW_MS)
        || now.saturating_sub(fetched_at) > 24 * 60 * 60 * 1000
    {
        return Err("社区提示源数据已过期".to_string());
    }

    let mut recent_posts_scanned = 0;
    let mut candidates = Vec::new();
    for raw in feed.tweets {
        let Some((post, comparison_text)) = validate_feed_post(raw, now) else {
            continue;
        };
        recent_posts_scanned += 1;
        let signal = classify_signal(&comparison_text);
        if matches!(signal, TiboSignal::Confirmed | TiboSignal::Likely) {
            candidates.push(Candidate {
                post: TiboPost { signal, ..post },
                comparison_text,
            });
        }
    }
    if recent_posts_scanned == 0 {
        return Err("社区提示源没有可验证的近期本人动态".to_string());
    }
    Ok((recent_posts_scanned, candidates))
}

fn validate_feed_post(raw: FeedPost, now: i64) -> Option<(TiboPost, String)> {
    if raw.id.is_empty() || raw.id.len() > 32 || !raw.id.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let expected_url = format!("https://x.com/{EXPECTED_HANDLE}/status/{}", raw.id);
    if raw.url != expected_url {
        return None;
    }
    let char_count = raw.text.chars().count();
    if char_count == 0
        || char_count > MAX_POST_TEXT_CHARS
        || raw
            .text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return None;
    }
    let published_at = DateTime::parse_from_rfc3339(&raw.at)
        .ok()?
        .timestamp_millis();
    if published_at > now.saturating_add(FUTURE_SKEW_MS)
        || now.saturating_sub(published_at) > RECENT_WINDOW_MS
    {
        return None;
    }
    let comparison_text = normalize_text(&raw.text)?;
    let text = truncate_text(&comparison_text, OUTPUT_TEXT_CHARS);
    Some((
        TiboPost {
            id: raw.id,
            text,
            published_at,
            url: expected_url,
            signal: TiboSignal::None,
        },
        comparison_text,
    ))
}

fn clean_text(value: &str, max_chars: usize) -> Option<String> {
    let normalized = normalize_text(value)?;
    Some(truncate_text(&normalized, max_chars))
}

fn truncate_text(normalized: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if normalized.chars().count() <= max_chars {
        return normalized.to_string();
    }
    let mut output: String = normalized.chars().take(max_chars - 1).collect();
    output.push('…');
    output
}

fn normalize_text(value: &str) -> Option<String> {
    if value.chars().any(forbidden_text_char) {
        return None;
    }
    let normalized = value
        .replace(['\u{2018}', '\u{2019}'], "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if normalized.is_empty() {
        return None;
    }
    Some(normalized)
}

fn forbidden_text_char(ch: char) -> bool {
    (ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
        || matches!(
            ch,
            '\u{061c}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
        )
}

fn classify_signal(text: &str) -> TiboSignal {
    let lower = text.to_ascii_lowercase();
    let negative = [
        "don't say reset",
        "do not say reset",
        "not a reset",
        "no reset",
        "won't reset",
        "will not reset",
        "never reset",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase));
    if negative {
        return TiboSignal::None;
    }

    let reset_mentioned = [
        "reset",
        "resets",
        "resetting",
        "refill",
        "refilled",
        "replenish",
        "replenished",
    ]
    .iter()
    .any(|word| contains_ascii_word(&lower, word))
        || lower.contains("réinitialis")
        || lower.contains("remis à zéro");
    let scope_mentioned = ["codex", "quota", "allowance", "limit", "limits"]
        .iter()
        .any(|word| contains_ascii_word(&lower, word))
        || [
            "usage limit",
            "rate limit",
            "weekly limit",
            "five-hour",
            "5h",
        ]
        .iter()
        .any(|phrase| lower.contains(phrase));
    if !reset_mentioned || !scope_mentioned {
        return TiboSignal::None;
    }

    let completion = [
        "have reset",
        "have been reset",
        "has been reset",
        "were reset",
        "was reset",
        "are reset",
        "limits reset",
        "reset usage limits",
        "we've reset",
        "we have reset",
        "just reset",
        "it is done",
        "it's done",
        "refilled",
        "replenished",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase));
    if completion {
        return TiboSignal::Confirmed;
    }

    let future = [
        "tomorrow",
        "soon",
        "will reset",
        "going to reset",
        "another reset",
        "coming reset",
        "promised a reset",
        "promise a reset",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase));
    if future {
        return TiboSignal::Likely;
    }
    TiboSignal::None
}

fn contains_ascii_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(start, _)| {
        let end = start + word.len();
        let before_is_word = text[..start]
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_');
        let after_is_word = text[end..]
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_');
        !before_is_word && !after_is_word
    })
}

fn select_candidates(mut candidates: Vec<Candidate>) -> Vec<Candidate> {
    candidates.sort_by(|left, right| right.post.published_at.cmp(&left.post.published_at));
    let confirmed = candidates
        .iter()
        .find(|candidate| candidate.post.signal == TiboSignal::Confirmed)
        .cloned();
    let likely = candidates
        .into_iter()
        .find(|candidate| candidate.post.signal == TiboSignal::Likely);
    [confirmed, likely].into_iter().flatten().collect()
}

fn verify_candidate(
    agent: &ureq::Agent,
    id: &str,
    expected_text: &str,
) -> Result<Option<(String, TiboSignal)>, String> {
    if id.is_empty() || id.len() > 32 || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return Ok(None);
    }
    let bytes = get_json(agent, PublicEndpoint::Oembed { id })?;
    let response: OembedResponse =
        serde_json::from_slice(&bytes).map_err(|_| "X 官方公开校验格式无效".to_string())?;
    if !valid_oembed_author(&response.author_url) {
        return Ok(None);
    }
    let official =
        extract_oembed_text(&response.html).ok_or_else(|| "X 官方公开校验正文无效".to_string())?;
    if normalize_text(expected_text).as_deref() != Some(official.as_str()) {
        return Ok(None);
    }
    let signal = classify_signal(&official);
    if !matches!(signal, TiboSignal::Confirmed | TiboSignal::Likely) {
        return Ok(None);
    }
    Ok(clean_text(&official, OUTPUT_TEXT_CHARS).map(|text| (text, signal)))
}

fn valid_oembed_author(author_url: &str) -> bool {
    author_url == EXPECTED_AUTHOR_URL
}

fn extract_oembed_text(html: &str) -> Option<String> {
    if html.len() > RESPONSE_LIMIT_BYTES || html.chars().any(forbidden_text_char) {
        return None;
    }
    let paragraph = html.find("<p ").or_else(|| html.find("<p>"))?;
    let content_start = html[paragraph..].find('>')? + paragraph + 1;
    let content_end = html[content_start..].find("</p>")? + content_start;
    let fragment = &html[content_start..content_end];

    let mut plain = String::with_capacity(fragment.len());
    let mut index = 0;
    while index < fragment.len() {
        let rest = &fragment[index..];
        if rest.starts_with('<') {
            let end = rest.find('>')?;
            let tag = rest[1..end].trim().to_ascii_lowercase();
            if tag == "br" || tag == "br/" || tag.starts_with("br ") {
                plain.push(' ');
            }
            index += end + 1;
            continue;
        }
        let ch = rest.chars().next()?;
        plain.push(ch);
        index += ch.len_utf8();
    }
    let decoded = decode_html_entities(&plain)?;
    normalize_text(&decoded)
}

fn decode_html_entities(value: &str) -> Option<String> {
    let mut output = String::with_capacity(value.len());
    let mut index = 0;
    while index < value.len() {
        let rest = &value[index..];
        if !rest.starts_with('&') {
            let ch = rest.chars().next()?;
            output.push(ch);
            index += ch.len_utf8();
            continue;
        }
        let end = rest.find(';')?;
        if end > 12 {
            return None;
        }
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" | "#39" => '\'',
            "nbsp" => ' ',
            "mdash" => '—',
            "ndash" => '–',
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                char::from_u32(u32::from_str_radix(&entity[2..], 16).ok()?)?
            }
            _ if entity.starts_with('#') => char::from_u32(entity[1..].parse().ok()?)?,
            _ => return None,
        };
        if forbidden_text_char(decoded) {
            return None;
        }
        output.push(decoded);
        index += end + 1;
    }
    Some(output)
}

fn intel_from_verified(
    mut posts: Vec<TiboPost>,
    recent_posts_scanned: usize,
    had_candidates: bool,
    now: i64,
) -> TiboIntel {
    posts.sort_by(|left, right| right.published_at.cmp(&left.published_at));
    posts.truncate(2);
    let signal = if posts
        .iter()
        .any(|post| post.signal == TiboSignal::Confirmed)
    {
        TiboSignal::Confirmed
    } else if posts.iter().any(|post| post.signal == TiboSignal::Likely) {
        TiboSignal::Likely
    } else if had_candidates {
        TiboSignal::Unknown
    } else {
        TiboSignal::None
    };
    let summary = match signal {
        TiboSignal::Confirmed => "Tibo 的公开动态已确认额度重置".to_string(),
        TiboSignal::Likely => "Tibo 的公开动态出现可能重置的预告".to_string(),
        TiboSignal::None => "最近 7 天未发现与额度重置有关的公开动态".to_string(),
        TiboSignal::Unknown => "发现候选动态，但未通过 X 官方公开校验".to_string(),
    };
    TiboIntel {
        account: format!("@{EXPECTED_HANDLE}"),
        source: SOURCE.to_string(),
        signal,
        summary,
        posts,
        recent_posts_scanned,
        checked_at: Some(now),
        poll_interval_mins: POLL_INTERVAL_MINS,
        state: MonitorSectionState {
            state: DataState::Fresh,
            updated_at: Some(now),
            error: None,
        },
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_786_512_000_000;

    fn fixture(tweet: &str) -> Feed {
        serde_json::from_str(&format!(
            r#"{{"version":1,"fetched_at":"2026-08-12T00:00:00.000Z","stale":false,"profile":{{"handle":"thsottiaux"}},"tweets":[{tweet}]}}"#
        ))
        .expect("valid fixture")
    }

    fn post(id: &str, text: &str, lane: &str, explicit: bool) -> String {
        format!(
            r#"{{"id":"{id}","url":"https://x.com/thsottiaux/status/{id}","text":{},"at":"2026-08-11T00:28:16.000Z","tibo_lane":"{lane}","explicit_reset_claim":{explicit}}}"#,
            serde_json::to_string(text).unwrap()
        )
    }

    #[test]
    fn projects_confirmed_likely_and_none_signals() {
        let confirmed = fixture(&post(
            "2086972933566857393",
            "Usage limits have been reset for Codex users.",
            "reset_announcement",
            true,
        ));
        let (_, confirmed) = candidates_from_feed(confirmed, NOW).unwrap();
        assert_eq!(confirmed[0].post.signal, TiboSignal::Confirmed);

        let likely = fixture(&post(
            "2087423996115681767",
            "Over 5M people have used Codex. I promised a reset. Little surprise tomorrow.",
            "reset_related",
            false,
        ));
        let (_, likely) = candidates_from_feed(likely, NOW).unwrap();
        assert_eq!(likely[0].post.signal, TiboSignal::Likely);

        let none = fixture(&post(
            "2087423996115681768",
            "Shipping a small UI improvement.",
            "reset_announcement",
            true,
        ));
        let (scanned, none) = candidates_from_feed(none, NOW).unwrap();
        assert_eq!(scanned, 1);
        assert!(none.is_empty());
        assert_eq!(
            intel_from_verified(Vec::new(), scanned, false, NOW).signal,
            TiboSignal::None
        );
    }

    #[test]
    fn rejects_negative_phrase_instead_of_guessing_reset() {
        assert_eq!(
            classify_signal("Don't say reset for Codex limits"),
            TiboSignal::None
        );
        assert_eq!(
            classify_signal("A Codex preset for limits arrives tomorrow"),
            TiboSignal::None
        );
    }

    #[test]
    fn serializes_typed_signals_for_the_frontend_contract() {
        assert_eq!(
            serde_json::to_string(&TiboSignal::Confirmed).unwrap(),
            r#""confirmed""#
        );
        assert_eq!(
            serde_json::to_string(&TiboSignal::Likely).unwrap(),
            r#""likely""#
        );
    }

    #[test]
    fn rejects_malicious_url_handle_oversize_and_controls() {
        let bad_url = post("2086972933566857393", "reset soon", "reset_related", false)
            .replace("https://x.com/thsottiaux/", "https://evil.example/");
        assert!(candidates_from_feed(fixture(&bad_url), NOW).is_err());

        let wrong_handle: Feed =
            serde_json::from_str(r#"{"version":1,"fetched_at":"2026-08-12T00:00:00.000Z","stale":false,"profile":{"handle":"not-tibo"},"tweets":[]}"#)
                .unwrap();
        assert!(candidates_from_feed(wrong_handle, NOW).is_err());

        let oversize = "x".repeat(MAX_POST_TEXT_CHARS + 1);
        assert!(candidates_from_feed(
            fixture(&post(
                "2086972933566857393",
                &oversize,
                "reset_related",
                false
            )),
            NOW
        )
        .is_err());

        let control = post(
            "2086972933566857393",
            "reset soon\u{0000}",
            "reset_related",
            false,
        );
        assert!(candidates_from_feed(fixture(&control), NOW).is_err());

        let bidi = post(
            "2086972933566857393",
            "reset soon\u{202e}moc.live",
            "reset_related",
            false,
        );
        assert!(candidates_from_feed(fixture(&bidi), NOW).is_err());
    }

    #[test]
    fn oembed_author_must_match_exactly() {
        assert!(valid_oembed_author("https://x.com/thsottiaux"));
        assert!(!valid_oembed_author("https://x.com/thsottiaux/"));
        assert!(!valid_oembed_author("https://x.com/other"));
        assert!(!valid_oembed_author(
            "https://x.com/thsottiaux@evil.example"
        ));
    }

    #[test]
    fn oembed_body_is_plain_text_and_entity_decoded() {
        let html = r#"<blockquote class="twitter-tweet"><p lang="en">Limits have been reset &amp; it&#39;s done.<br>Enjoy.</p>&mdash; Tibo</blockquote>"#;
        assert_eq!(
            extract_oembed_text(html).as_deref(),
            Some("Limits have been reset & it's done. Enjoy.")
        );
        assert!(
            extract_oembed_text("<blockquote><p>trusted\u{202e}evil</p></blockquote>").is_none()
        );
        let bounded = truncate_text(&"🦀".repeat(400), OUTPUT_TEXT_CHARS);
        assert_eq!(bounded.chars().count(), OUTPUT_TEXT_CHARS);
        assert!(bounded.ends_with('…'));
    }

    #[test]
    fn rejects_stale_feed_and_zero_valid_posts() {
        let stale: Feed = serde_json::from_str(
            r#"{"version":1,"fetched_at":"2026-08-12T00:00:00.000Z","stale":true,"profile":{"handle":"thsottiaux"},"tweets":[]}"#,
        )
        .unwrap();
        assert!(candidates_from_feed(stale, NOW).is_err());

        let empty: Feed = serde_json::from_str(
            r#"{"version":1,"fetched_at":"2026-08-12T00:00:00.000Z","stale":false,"profile":{"handle":"thsottiaux"},"tweets":[]}"#,
        )
        .unwrap();
        assert!(candidates_from_feed(empty, NOW).is_err());
    }

    #[test]
    #[ignore = "requires explicit opt-in network access"]
    fn live_public_feed_smoke_test() {
        if std::env::var("CODEX_MONITOR_TIBO_LIVE_TEST").as_deref() != Ok("1") {
            return;
        }
        let intel = fetch_tibo_intel().expect("public feed should be readable");
        println!(
            "TIBO_LIVE signal={:?} verified_posts={} recent_scanned={}",
            intel.signal,
            intel.posts.len(),
            intel.recent_posts_scanned
        );
    }
}
