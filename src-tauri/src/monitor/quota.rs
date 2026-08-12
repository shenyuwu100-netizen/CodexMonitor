use std::collections::HashSet;

use serde_json::{Map, Value};

use super::types::{DataConfidence, QuotaSource, QuotaWindow};

fn field<'a>(record: &'a Map<String, Value>, camel: &str, snake: &str) -> Option<&'a Value> {
    record.get(camel).or_else(|| record.get(snake))
}

fn finite_number(value: Option<&Value>) -> Option<f64> {
    let number = match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }?;
    number.is_finite().then_some(number)
}

fn integer(value: Option<&Value>) -> Option<i64> {
    finite_number(value).and_then(|number| {
        if number >= i64::MIN as f64 && number <= i64::MAX as f64 {
            Some(number.round() as i64)
        } else {
            None
        }
    })
}

fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn reset_millis(value: Option<&Value>) -> Option<i64> {
    integer(value)
        .filter(|value| *value > 0)
        .and_then(|value| value.checked_mul(if value < 1_000_000_000_000 { 1000 } else { 1 }))
}

pub(crate) fn remaining_percent(used_percent: Option<f64>) -> Option<f64> {
    used_percent
        .filter(|value| value.is_finite())
        .map(|value| (100.0 - value).clamp(0.0, 100.0))
}

fn close_to(duration: i64, target: i64) -> bool {
    let tolerance = if target == 10_080 { 180 } else { 30 };
    (duration - target).abs() <= tolerance
}

fn duration_label(duration: Option<i64>) -> Option<String> {
    let duration = duration.filter(|value| *value > 0)?;
    if close_to(duration, 10_080) {
        return Some("Weekly".to_string());
    }
    if close_to(duration, 300) {
        return Some("5 小时".to_string());
    }
    if duration % 10_080 == 0 {
        return Some(format!("{} 周", duration / 10_080));
    }
    if duration % 1_440 == 0 {
        return Some(format!("{} 天", duration / 1_440));
    }
    if duration % 60 == 0 {
        return Some(format!("{} 小时", duration / 60));
    }
    Some(format!("{duration} 分钟"))
}

fn normalize_window(
    value: &Value,
    source: QuotaSource,
    limit_id: Option<&str>,
    limit_name: Option<&str>,
    ordinal: usize,
) -> Option<QuotaWindow> {
    let record = value.as_object()?;
    let used = finite_number(field(record, "usedPercent", "used_percent"));
    let duration = integer(field(record, "windowDurationMins", "window_duration_mins"))
        .filter(|value| *value > 0);
    let resets_at = reset_millis(field(record, "resetsAt", "resets_at"));
    if used.is_none() && duration.is_none() && resets_at.is_none() {
        return None;
    }

    let embedded_name = text(field(record, "limitName", "limit_name"));
    let label = embedded_name
        .or_else(|| limit_name.map(ToOwned::to_owned))
        .or_else(|| duration_label(duration))
        .unwrap_or_else(|| "Codex 额度".to_string());
    let source_name = match source {
        QuotaSource::Primary => "primary",
        QuotaSource::Secondary => "secondary",
        QuotaSource::Named => "named",
    };
    let id = format!(
        "{}:{source_name}:{}:{}",
        limit_id.unwrap_or("codex"),
        duration
            .map(|value| value.to_string())
            .unwrap_or_else(|| "unknown".into()),
        ordinal
    );

    Some(QuotaWindow {
        id,
        label,
        used_percent: used,
        remaining_percent: remaining_percent(used),
        window_duration_mins: duration,
        resets_at,
        source,
        available: true,
        confidence: DataConfidence::Live,
    })
}

fn rate_limits_payload(value: &Value) -> &Value {
    let result = value.get("result").unwrap_or(value);
    result
        .get("rateLimits")
        .or_else(|| result.get("rate_limits"))
        .unwrap_or(result)
}

fn push_container_windows(
    output: &mut Vec<QuotaWindow>,
    container: &Value,
    source_for_named: QuotaSource,
    ordinal: &mut usize,
) {
    let Some(record) = container.as_object() else {
        return;
    };
    let limit_id = text(field(record, "limitId", "limit_id"));
    let limit_name = text(field(record, "limitName", "limit_name"));
    for (key, source) in [
        ("primary", QuotaSource::Primary),
        ("secondary", QuotaSource::Secondary),
    ] {
        if let Some(window) = record.get(key).and_then(|window| {
            let effective_source = if source_for_named == QuotaSource::Named {
                QuotaSource::Named
            } else {
                source
            };
            normalize_window(
                window,
                effective_source,
                limit_id.as_deref(),
                limit_name.as_deref(),
                *ordinal,
            )
        }) {
            *ordinal += 1;
            output.push(window);
        }
    }
}

/// Converts the complete response into an authoritative, dynamic window list.
/// Missing windows stay missing; this function never synthesizes a session/5-hour lane.
pub(crate) fn normalize_quota_windows(response: &Value) -> Vec<QuotaWindow> {
    let payload = rate_limits_payload(response);
    let mut windows = Vec::new();
    let mut ordinal = 0;
    push_container_windows(&mut windows, payload, QuotaSource::Primary, &mut ordinal);

    let result = response.get("result").unwrap_or(response);
    let named = result
        .get("rateLimitsByLimitId")
        .or_else(|| result.get("rate_limits_by_limit_id"))
        .or_else(|| {
            payload
                .get("rateLimitsByLimitId")
                .or_else(|| payload.get("rate_limits_by_limit_id"))
        });
    if let Some(named) = named.and_then(Value::as_object) {
        let mut entries: Vec<_> = named.iter().collect();
        entries.sort_by(|left, right| left.0.cmp(right.0));
        for (id, value) in entries {
            let mut owned = value.clone();
            if let Some(record) = owned.as_object_mut() {
                if !record.contains_key("limitId") && !record.contains_key("limit_id") {
                    record.insert("limitId".to_string(), Value::String(id.clone()));
                }
            }
            push_container_windows(&mut windows, &owned, QuotaSource::Named, &mut ordinal);
        }
    }

    // Some protocol versions return the named limit object itself as a single window.
    if windows.is_empty() && payload.as_object().is_some() {
        if let Some(window) = normalize_window(
            payload,
            QuotaSource::Named,
            payload
                .get("limitId")
                .or_else(|| payload.get("limit_id"))
                .and_then(Value::as_str),
            payload
                .get("limitName")
                .or_else(|| payload.get("limit_name"))
                .and_then(Value::as_str),
            ordinal,
        ) {
            windows.push(window);
        }
    }

    let mut seen = HashSet::new();
    windows.retain(|window| {
        let key = format!(
            "{}|{:?}|{:?}|{:?}",
            window.label.to_ascii_lowercase(),
            window.window_duration_mins,
            window.resets_at,
            window.used_percent
        );
        seen.insert(key)
    });
    windows
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{duration_label, normalize_quota_windows, remaining_percent};

    #[test]
    fn remaining_is_inverse_and_clamped() {
        assert_eq!(remaining_percent(Some(14.0)), Some(86.0));
        assert_eq!(remaining_percent(Some(-5.0)), Some(100.0));
        assert_eq!(remaining_percent(Some(120.0)), Some(0.0));
        assert_eq!(remaining_percent(None), None);
    }

    #[test]
    fn weekly_only_does_not_create_five_hour_window() {
        let windows = normalize_quota_windows(&json!({
            "result": { "rateLimits": {
                "limitId": "codex",
                "limitName": null,
                "primary": {
                    "usedPercent": 14,
                    "windowDurationMins": 10080,
                    "resetsAt": 1787128879
                },
                "secondary": null
            }}
        }));
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].label, "Weekly");
        assert_eq!(windows[0].remaining_percent, Some(86.0));
        assert!(!windows.iter().any(|window| window.label.contains("5 小时")));
    }

    #[test]
    fn known_window_labels_tolerate_small_protocol_variance() {
        assert_eq!(duration_label(Some(10_000)).as_deref(), Some("Weekly"));
        assert_eq!(duration_label(Some(315)).as_deref(), Some("5 小时"));
        assert_eq!(duration_label(Some(360)).as_deref(), Some("6 小时"));
    }

    #[test]
    fn invalid_usage_stays_unknown_not_zero() {
        let windows = normalize_quota_windows(&json!({
            "primary": {
                "used_percent": "not-a-number",
                "window_duration_mins": 1440,
                "resets_at": 1787128879
            }
        }));
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].used_percent, None);
        assert_eq!(windows[0].remaining_percent, None);
    }

    #[test]
    fn named_windows_are_dynamic_and_bad_siblings_are_skipped() {
        let windows = normalize_quota_windows(&json!({
            "result": {
                "rateLimits": { "primary": null, "secondary": null },
                "rateLimitsByLimitId": {
                    "daily": { "limitName": "Daily", "primary": {
                        "usedPercent": 25, "windowDurationMins": 1440
                    }},
                    "broken": { "primary": { "usedPercent": "bad" } }
                }
            }
        }));
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].label, "Daily");
        assert_eq!(windows[0].remaining_percent, Some(75.0));
    }
}
