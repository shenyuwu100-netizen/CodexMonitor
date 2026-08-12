use chrono::DateTime;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::env;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(test)]
use std::io::{BufRead, BufReader};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt as UnixMetadataExt;
#[cfg(windows)]
use std::os::windows::fs::MetadataExt as WindowsMetadataExt;

use super::types::DataConfidence;

const MAX_CANDIDATES: usize = 20;
const MAX_FILES_TO_READ: usize = 3;
const MAX_RECENT_DAY_DIRS: usize = 7;
const MAX_RECENT_YEARS: usize = 2;
const MAX_LINE_BYTES: usize = 512 * 1024;
const MIN_REFRESH_INTERVAL: Duration = Duration::from_secs(10);
const RECENT_ACTIVITY_AGE: Duration = Duration::from_secs(5 * 60);
const GIT_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_GIT_OUTPUT_BYTES: u64 = 64 * 1024;
const SESSION_READ_BUFFER_BYTES: usize = 64 * 1024;
const SESSION_PREFIX_FINGERPRINT_BYTES: u64 = 4 * 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LocalSessionSource {
    Sessions,
    ArchivedSessions,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalTokenUsage {
    pub(crate) total_tokens: Option<i64>,
    pub(crate) input_tokens: Option<i64>,
    pub(crate) cached_input_tokens: Option<i64>,
    pub(crate) output_tokens: Option<i64>,
    pub(crate) reasoning_output_tokens: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalSessionSnapshot {
    pub(crate) thread_id: Option<String>,
    pub(crate) thread_name: Option<String>,
    pub(crate) cwd: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) last_activity_at_ms: Option<i64>,
    pub(crate) total_token_usage: Option<LocalTokenUsage>,
    pub(crate) last_token_usage: Option<LocalTokenUsage>,
    pub(crate) model_context_window: Option<i64>,
    pub(crate) confidence: DataConfidence,
    pub(crate) source: LocalSessionSource,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitProject {
    pub(crate) root: String,
    pub(crate) repository: String,
    pub(crate) branch: Option<String>,
}

#[derive(Debug)]
pub(crate) struct LocalSessionProvider {
    codex_home: Option<PathBuf>,
    refresh_interval: Duration,
    state: Mutex<ProviderState>,
}

#[derive(Debug, Default)]
struct ProviderState {
    snapshot: Option<LocalSessionSnapshot>,
    selected: Option<FileSignature>,
    parse_cache: Option<SessionParseCache>,
    last_scan: Option<Instant>,
    #[cfg(test)]
    total_bytes_read: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileSignature {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
    identity: FileIdentity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileIdentity {
    #[cfg(windows)]
    creation_time: u64,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(not(any(unix, windows)))]
    created: Option<SystemTime>,
}

#[derive(Debug, Clone)]
struct Candidate {
    signature: FileSignature,
    source: LocalSessionSource,
}

#[derive(Debug, Clone)]
struct SessionParseCache {
    signature: FileSignature,
    source: LocalSessionSource,
    parsed: ParsedSession,
    /// Byte offset immediately after the most recent newline. Bytes after this
    /// position are retained only as a bounded, not-yet-parseable JSONL tail.
    complete_line_offset: u64,
    partial_tail: Vec<u8>,
    partial_too_long: bool,
    prefix_len: u64,
    prefix_fingerprint: u64,
}

impl Default for LocalSessionProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalSessionProvider {
    /// Builds the provider from CODEX_HOME, falling back only to USERPROFILE/.codex.
    /// The initial refresh is deliberately best-effort so a missing Codex install does
    /// not prevent the monitor from starting.
    pub(crate) fn new() -> Self {
        Self::build(resolve_codex_home(), MIN_REFRESH_INTERVAL)
    }

    #[cfg(test)]
    fn with_codex_home(codex_home: PathBuf) -> Self {
        Self::build(Some(codex_home), MIN_REFRESH_INTERVAL)
    }

    fn build(codex_home: Option<PathBuf>, refresh_interval: Duration) -> Self {
        let provider = Self {
            codex_home,
            refresh_interval,
            state: Mutex::new(ProviderState::default()),
        };
        let _ = provider.refresh();
        provider
    }

    /// Performs an explicit bounded rescan. At most three of the twenty newest
    /// candidates are opened; normally only the newest file is read.
    pub(crate) fn refresh(&self) -> Result<Option<LocalSessionSnapshot>, String> {
        let candidates = self
            .codex_home
            .as_deref()
            .map(discover_candidates)
            .unwrap_or_default();
        let now_ms = system_time_ms(SystemTime::now());

        let prior_cache = {
            let mut state = self.lock_state()?;
            state.last_scan = Some(Instant::now());
            if candidates.is_empty() {
                state.selected = None;
                state.snapshot = None;
                state.parse_cache = None;
                return Ok(None);
            }

            let newest = &candidates[0];
            if state.selected.as_ref() == Some(&newest.signature) {
                if let Some(snapshot) = state.snapshot.as_mut() {
                    snapshot.confidence = confidence_for_source_activity(
                        snapshot.source,
                        snapshot.last_activity_at_ms,
                        now_ms,
                    );
                }
                return Ok(state.snapshot.clone());
            }
            state.parse_cache.clone()
        };

        let mut first_error = None;
        for candidate in candidates.iter().take(MAX_FILES_TO_READ) {
            let reusable = prior_cache.as_ref().filter(|cache| {
                cache.signature.path == candidate.signature.path && cache.source == candidate.source
            });
            match parse_candidate(candidate, now_ms, reusable) {
                Ok((snapshot, cache, _bytes_read)) => {
                    let mut state = self.lock_state()?;
                    state.selected = Some(candidate.signature.clone());
                    state.snapshot = Some(snapshot.clone());
                    state.parse_cache = Some(cache);
                    #[cfg(test)]
                    {
                        state.total_bytes_read = state.total_bytes_read.saturating_add(_bytes_read);
                    }
                    return Ok(Some(snapshot));
                }
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }

        Err(first_error.unwrap_or_else(|| "no readable local Codex session".to_string()))
    }

    /// Returns the cached snapshot between low-frequency rescans. This avoids a
    /// recursive historical scan in a one-second UI polling loop.
    pub(crate) fn refresh_if_due(&self) -> Result<Option<LocalSessionSnapshot>, String> {
        {
            let mut state = self.lock_state()?;
            let is_due = state
                .last_scan
                .map(|last_scan| last_scan.elapsed() >= self.refresh_interval)
                .unwrap_or(true);
            if !is_due {
                let now_ms = system_time_ms(SystemTime::now());
                if let Some(snapshot) = state.snapshot.as_mut() {
                    snapshot.confidence = confidence_for_source_activity(
                        snapshot.source,
                        snapshot.last_activity_at_ms,
                        now_ms,
                    );
                }
                return Ok(state.snapshot.clone());
            }
        }
        self.refresh()
    }

    #[cfg(test)]
    fn snapshot(&self) -> Option<LocalSessionSnapshot> {
        let mut state = self.state.lock().ok()?;
        let now_ms = system_time_ms(SystemTime::now());
        if let Some(snapshot) = state.snapshot.as_mut() {
            snapshot.confidence = confidence_for_source_activity(
                snapshot.source,
                snapshot.last_activity_at_ms,
                now_ms,
            );
        }
        state.snapshot.clone()
    }

    fn lock_state(&self) -> Result<std::sync::MutexGuard<'_, ProviderState>, String> {
        self.state
            .lock()
            .map_err(|_| "local session provider state is unavailable".to_string())
    }
}

fn resolve_codex_home() -> Option<PathBuf> {
    env::var_os("CODEX_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("USERPROFILE")
                .filter(|value| !value.is_empty())
                .map(|value| PathBuf::from(value).join(".codex"))
        })
        .or_else(|| {
            env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|value| PathBuf::from(value).join(".codex"))
        })
}

fn discover_candidates(codex_home: &Path) -> Vec<Candidate> {
    let mut candidates = Vec::with_capacity(MAX_CANDIDATES);
    let sessions_root = codex_home.join("sessions");
    let archived_root = codex_home.join("archived_sessions");

    // A few old installations used a flat sessions directory. Supporting files
    // directly inside this exact root remains bounded and does not broaden scope.
    collect_jsonl_candidates(
        &sessions_root,
        LocalSessionSource::Sessions,
        &mut candidates,
    );

    for day_dir in recent_session_day_dirs(&sessions_root) {
        collect_jsonl_candidates(&day_dir, LocalSessionSource::Sessions, &mut candidates);
    }

    // Archived rollouts are stored flat. Never recurse below this exact directory.
    collect_jsonl_candidates(
        &archived_root,
        LocalSessionSource::ArchivedSessions,
        &mut candidates,
    );

    candidates.sort_by(compare_candidates);
    candidates.truncate(MAX_CANDIDATES);
    candidates
}

fn recent_session_day_dirs(sessions_root: &Path) -> Vec<PathBuf> {
    let mut years = numeric_child_dirs(sessions_root, 4, 1970, 9999);
    years.sort_by(|left, right| right.0.cmp(&left.0));
    years.truncate(MAX_RECENT_YEARS);

    let mut days = Vec::new();
    for (year, year_dir) in years {
        for (month, month_dir) in numeric_child_dirs(&year_dir, 2, 1, 12) {
            for (day, day_dir) in numeric_child_dirs(&month_dir, 2, 1, 31) {
                days.push(((year, month, day), day_dir));
            }
        }
    }

    days.sort_by(|left, right| right.0.cmp(&left.0));
    days.truncate(MAX_RECENT_DAY_DIRS);
    days.into_iter().map(|(_, path)| path).collect()
}

fn numeric_child_dirs(
    parent: &Path,
    width: usize,
    minimum: u32,
    maximum: u32,
) -> Vec<(u32, PathBuf)> {
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };

    entries
        .flatten()
        .filter_map(|entry| {
            let file_type = entry.file_type().ok()?;
            if !file_type.is_dir() || file_type.is_symlink() {
                return None;
            }
            let name = entry.file_name();
            let name = name.to_str()?;
            if name.len() != width || !name.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            let number = name.parse::<u32>().ok()?;
            (minimum..=maximum)
                .contains(&number)
                .then(|| (number, entry.path()))
        })
        .collect()
}

fn collect_jsonl_candidates(
    directory: &Path,
    source: LocalSessionSource,
    candidates: &mut Vec<Candidate>,
) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };

    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() || file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        let is_jsonl = path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(|extension| extension.eq_ignore_ascii_case("jsonl"))
            .unwrap_or(false);
        if !is_jsonl {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let candidate = Candidate {
            signature: FileSignature {
                path,
                modified: metadata.modified().unwrap_or(UNIX_EPOCH),
                len: metadata.len(),
                identity: file_identity(&metadata),
            },
            source,
        };
        insert_candidate(candidates, candidate);
    }
}

fn file_identity(metadata: &fs::Metadata) -> FileIdentity {
    #[cfg(windows)]
    {
        return FileIdentity {
            creation_time: metadata.creation_time(),
        };
    }
    #[cfg(unix)]
    {
        return FileIdentity {
            device: metadata.dev(),
            inode: metadata.ino(),
        };
    }
    #[cfg(not(any(unix, windows)))]
    {
        FileIdentity {
            created: metadata.created().ok(),
        }
    }
}

fn insert_candidate(candidates: &mut Vec<Candidate>, candidate: Candidate) {
    candidates.push(candidate);
    candidates.sort_by(compare_candidates);
    candidates.truncate(MAX_CANDIDATES);
}

fn compare_candidates(left: &Candidate, right: &Candidate) -> Ordering {
    source_priority(left.source)
        .cmp(&source_priority(right.source))
        .then_with(|| right.signature.modified.cmp(&left.signature.modified))
        .then_with(|| right.signature.path.cmp(&left.signature.path))
}

fn source_priority(source: LocalSessionSource) -> u8 {
    match source {
        LocalSessionSource::Sessions => 0,
        LocalSessionSource::ArchivedSessions => 1,
    }
}

fn parse_candidate(
    candidate: &Candidate,
    now_ms: Option<i64>,
    previous: Option<&SessionParseCache>,
) -> Result<(LocalSessionSnapshot, SessionParseCache, u64), String> {
    let mut file = File::open(&candidate.signature.path)
        .map_err(|error| format!("failed to open local Codex session: {error}"))?;
    let identity_matches = previous.is_some_and(|cache| {
        cache.signature.path == candidate.signature.path
            && cache.signature.identity == candidate.signature.identity
            && cache.source == candidate.source
    });
    let requested_prefix_len = if identity_matches {
        previous.map_or(0, |cache| cache.prefix_len)
    } else {
        candidate
            .signature
            .len
            .min(SESSION_PREFIX_FINGERPRINT_BYTES)
    };
    let (prefix_fingerprint, prefix_bytes_read) =
        session_prefix_fingerprint(&mut file, requested_prefix_len)
            .map_err(|error| format!("failed to fingerprint local Codex session: {error}"))?;

    let can_append = previous.is_some_and(|cache| {
        identity_matches
            && cache.signature.len <= candidate.signature.len
            && cache.prefix_fingerprint == prefix_fingerprint
            && (cache.signature.len < candidate.signature.len
                || cache.signature == candidate.signature)
    });

    let mut cache = if can_append {
        previous.cloned().expect("append cache")
    } else {
        SessionParseCache {
            signature: candidate.signature.clone(),
            source: candidate.source,
            parsed: ParsedSession::default(),
            complete_line_offset: 0,
            partial_tail: Vec::with_capacity(8 * 1024),
            partial_too_long: false,
            prefix_len: prefix_bytes_read,
            prefix_fingerprint,
        }
    };
    let start = if can_append { cache.signature.len } else { 0 };
    let appended_bytes = read_session_region(&mut file, start, candidate.signature.len, &mut cache)
        .map_err(|error| format!("failed to read local Codex session: {error}"))?;

    cache.signature = candidate.signature.clone();
    cache.source = candidate.source;
    cache.prefix_len = prefix_bytes_read;
    cache.prefix_fingerprint = prefix_fingerprint;

    let modified_ms = system_time_ms(candidate.signature.modified);
    let last_activity_at_ms = max_optional_i64(cache.parsed.last_activity_at_ms, modified_ms);
    let confidence = confidence_for_source_activity(candidate.source, last_activity_at_ms, now_ms);
    let snapshot = LocalSessionSnapshot {
        thread_id: cache.parsed.thread_id.clone(),
        thread_name: cache.parsed.thread_name.clone(),
        cwd: cache.parsed.cwd.clone(),
        model: cache.parsed.model.clone(),
        last_activity_at_ms,
        total_token_usage: cache.parsed.total_token_usage.clone(),
        last_token_usage: cache.parsed.last_token_usage.clone(),
        model_context_window: cache.parsed.model_context_window,
        confidence,
        source: candidate.source,
    };
    Ok((
        snapshot,
        cache,
        prefix_bytes_read.saturating_add(appended_bytes),
    ))
}

fn session_prefix_fingerprint(file: &mut File, limit: u64) -> io::Result<(u64, u64)> {
    file.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::with_capacity(limit as usize);
    file.take(limit).read_to_end(&mut bytes)?;
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in &bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Ok((hash, bytes.len() as u64))
}

fn read_session_region(
    file: &mut File,
    start: u64,
    end: u64,
    cache: &mut SessionParseCache,
) -> io::Result<u64> {
    if start > end {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "session file shrank during refresh",
        ));
    }
    file.seek(SeekFrom::Start(start))?;
    let expected = end - start;
    let mut reader = file.take(expected);
    let mut buffer = [0_u8; SESSION_READ_BUFFER_BYTES];
    let mut read_total = 0_u64;
    let mut absolute_offset = start;

    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        read_total = read_total.saturating_add(read as u64);
        for byte in &buffer[..read] {
            absolute_offset = absolute_offset.saturating_add(1);
            if *byte == b'\n' {
                if !cache.partial_too_long && !cache.partial_tail.is_empty() {
                    if cache.partial_tail.last() == Some(&b'\r') {
                        cache.partial_tail.pop();
                    }
                    parse_safe_record(&cache.partial_tail, &mut cache.parsed);
                }
                cache.partial_tail.clear();
                cache.partial_too_long = false;
                cache.complete_line_offset = absolute_offset;
            } else if !cache.partial_too_long {
                if cache.partial_tail.len() < MAX_LINE_BYTES {
                    cache.partial_tail.push(*byte);
                } else {
                    cache.partial_tail.clear();
                    cache.partial_too_long = true;
                }
            }
        }
    }

    if read_total != expected {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "session file changed while reading",
        ));
    }
    Ok(read_total)
}

/// Reads one line without ever retaining more than MAX_LINE_BYTES. Oversized
/// prompt/tool/response records are discarded incrementally through BufRead.
#[cfg(test)]
fn read_bounded_line<R: BufRead>(reader: &mut R, output: &mut Vec<u8>) -> io::Result<Option<bool>> {
    output.clear();
    let mut saw_bytes = false;
    let mut too_long = false;

    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return if saw_bytes {
                Ok(Some(!too_long))
            } else {
                Ok(None)
            };
        }
        saw_bytes = true;
        let newline = available.iter().position(|byte| *byte == b'\n');
        let take = newline.unwrap_or(available.len());

        if !too_long {
            if output.len().saturating_add(take) <= MAX_LINE_BYTES {
                output.extend_from_slice(&available[..take]);
            } else {
                output.clear();
                too_long = true;
            }
        }

        let consumed = take + usize::from(newline.is_some());
        reader.consume(consumed);
        if newline.is_some() {
            return Ok(Some(!too_long));
        }
    }
}

#[derive(Debug, Clone, Default)]
struct ParsedSession {
    saw_session_meta: bool,
    thread_id: Option<String>,
    thread_name: Option<String>,
    cwd: Option<String>,
    model: Option<String>,
    last_activity_at_ms: Option<i64>,
    total_token_usage: Option<LocalTokenUsage>,
    last_token_usage: Option<LocalTokenUsage>,
    model_context_window: Option<i64>,
}

fn parse_safe_record(line: &[u8], parsed: &mut ParsedSession) {
    let Ok(envelope) = serde_json::from_slice::<RecordEnvelope>(line) else {
        return;
    };
    parsed.last_activity_at_ms = max_optional_i64(
        parsed.last_activity_at_ms,
        envelope.timestamp.and_then(Scalar::into_timestamp_ms),
    );

    let record_type = envelope.record_type.as_deref().unwrap_or("");
    let payload_type = envelope
        .payload
        .as_ref()
        .and_then(|payload| payload.payload_type.as_deref())
        .unwrap_or("");

    if matches!(record_type, "session_meta" | "sessionMeta") {
        parse_session_meta(line, parsed);
    } else if matches!(record_type, "turn_context" | "turnContext") {
        parse_turn_context(line, parsed);
    } else if matches!(record_type, "event_msg" | "eventMsg" | "")
        && matches!(payload_type, "token_count" | "tokenCount")
    {
        parse_token_count(line, parsed);
    }
}

fn parse_session_meta(line: &[u8], parsed: &mut ParsedSession) {
    let Ok(record) = serde_json::from_slice::<SessionMetaRecord>(line) else {
        return;
    };
    let Some(payload) = record.payload else {
        return;
    };

    // The first session_meta is the rollout's canonical identity. Forked or
    // appended metadata must never replace it.
    if !parsed.saw_session_meta {
        parsed.saw_session_meta = true;
        parsed.thread_id = first_nonempty([payload.id, payload.thread_id, payload.session_id]);
        parsed.cwd = clean_string(payload.cwd);
        parsed.model = clean_string(payload.model);
    }
    if let Some(thread_name) = clean_string(payload.thread_name) {
        parsed.thread_name = Some(thread_name);
    }
    parsed.last_activity_at_ms = max_optional_i64(
        parsed.last_activity_at_ms,
        payload.timestamp.and_then(Scalar::into_timestamp_ms),
    );
}

fn parse_turn_context(line: &[u8], parsed: &mut ParsedSession) {
    let Ok(record) = serde_json::from_slice::<TurnContextRecord>(line) else {
        return;
    };
    let Some(payload) = record.payload else {
        return;
    };
    if let Some(cwd) = clean_string(payload.cwd.or(payload.working_directory)) {
        parsed.cwd = Some(cwd);
    }
    if let Some(model) = clean_string(payload.model) {
        parsed.model = Some(model);
    }
}

fn parse_token_count(line: &[u8], parsed: &mut ParsedSession) {
    let Ok(record) = serde_json::from_slice::<TokenCountRecord>(line) else {
        return;
    };
    let Some(payload) = record.payload else {
        return;
    };
    let Some(info) = payload.info else {
        return;
    };

    if let Some(total) = info.total_token_usage {
        parsed.total_token_usage = LocalTokenUsage::from_raw(total);
    }
    if let Some(last) = info.last_token_usage {
        parsed.last_token_usage = LocalTokenUsage::from_raw(last);
    }
    if let Some(context_window) = info.model_context_window {
        // Zero means unavailable in several protocol generations. Preserve
        // unknown as None rather than presenting a misleading empty context.
        parsed.model_context_window = context_window.into_positive_i64();
    }
}

impl LocalTokenUsage {
    fn from_raw(raw: RawTokenUsage) -> Option<Self> {
        let explicit_total = raw.total_tokens.and_then(Scalar::into_nonnegative_i64);
        let input_tokens = raw.input_tokens.and_then(Scalar::into_nonnegative_i64);
        let cached_input_tokens = raw
            .cached_input_tokens
            .and_then(Scalar::into_nonnegative_i64);
        let output_tokens = raw.output_tokens.and_then(Scalar::into_nonnegative_i64);
        let reasoning_output_tokens = raw
            .reasoning_output_tokens
            .and_then(Scalar::into_nonnegative_i64);

        if explicit_total.is_none()
            && input_tokens.is_none()
            && cached_input_tokens.is_none()
            && output_tokens.is_none()
            && reasoning_output_tokens.is_none()
        {
            return None;
        }

        let total_tokens = explicit_total.or_else(|| match (input_tokens, output_tokens) {
            (Some(input), Some(output)) => input.checked_add(output),
            (Some(input), None) => Some(input),
            (None, Some(output)) => Some(output),
            (None, None) => None,
        });

        Some(Self {
            total_tokens,
            input_tokens,
            cached_input_tokens,
            output_tokens,
            reasoning_output_tokens,
        })
    }
}

#[derive(Deserialize)]
struct RecordEnvelope {
    #[serde(rename = "type")]
    record_type: Option<String>,
    timestamp: Option<Scalar>,
    payload: Option<PayloadTypeEnvelope>,
}

#[derive(Deserialize)]
struct PayloadTypeEnvelope {
    #[serde(rename = "type")]
    payload_type: Option<String>,
}

#[derive(Deserialize)]
struct SessionMetaRecord {
    payload: Option<SessionMetaPayload>,
}

#[derive(Deserialize)]
struct SessionMetaPayload {
    #[serde(alias = "sessionId")]
    session_id: Option<String>,
    id: Option<String>,
    #[serde(alias = "threadId")]
    thread_id: Option<String>,
    #[serde(alias = "threadName")]
    thread_name: Option<String>,
    cwd: Option<String>,
    model: Option<String>,
    timestamp: Option<Scalar>,
}

#[derive(Deserialize)]
struct TurnContextRecord {
    payload: Option<TurnContextPayload>,
}

#[derive(Deserialize)]
struct TurnContextPayload {
    cwd: Option<String>,
    #[serde(alias = "workingDirectory")]
    working_directory: Option<String>,
    model: Option<String>,
}

#[derive(Deserialize)]
struct TokenCountRecord {
    payload: Option<TokenCountPayload>,
}

#[derive(Deserialize)]
struct TokenCountPayload {
    info: Option<TokenCountInfo>,
}

#[derive(Deserialize)]
struct TokenCountInfo {
    #[serde(alias = "totalTokenUsage")]
    total_token_usage: Option<RawTokenUsage>,
    #[serde(alias = "lastTokenUsage")]
    last_token_usage: Option<RawTokenUsage>,
    #[serde(alias = "modelContextWindow")]
    model_context_window: Option<Scalar>,
}

#[derive(Deserialize)]
struct RawTokenUsage {
    #[serde(alias = "totalTokens")]
    total_tokens: Option<Scalar>,
    #[serde(alias = "inputTokens")]
    input_tokens: Option<Scalar>,
    #[serde(
        alias = "cachedInputTokens",
        alias = "cache_read_input_tokens",
        alias = "cacheReadInputTokens"
    )]
    cached_input_tokens: Option<Scalar>,
    #[serde(alias = "outputTokens")]
    output_tokens: Option<Scalar>,
    #[serde(alias = "reasoningOutputTokens")]
    reasoning_output_tokens: Option<Scalar>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Scalar {
    Signed(i64),
    Unsigned(u64),
    Float(f64),
    Text(String),
}

impl Scalar {
    fn into_nonnegative_i64(self) -> Option<i64> {
        match self {
            Self::Signed(value) => (value >= 0).then_some(value),
            Self::Unsigned(value) => i64::try_from(value).ok(),
            Self::Float(value) => (value.is_finite() && value >= 0.0 && value <= i64::MAX as f64)
                .then_some(value as i64),
            Self::Text(value) => value
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite() && *value >= 0.0 && *value <= i64::MAX as f64)
                .map(|value| value as i64),
        }
    }

    fn into_positive_i64(self) -> Option<i64> {
        self.into_nonnegative_i64().filter(|value| *value > 0)
    }

    fn into_timestamp_ms(self) -> Option<i64> {
        let numeric = match self {
            Self::Text(value) => {
                if let Ok(timestamp) = DateTime::parse_from_rfc3339(value.trim()) {
                    return Some(timestamp.timestamp_millis());
                }
                value.trim().parse::<f64>().ok().and_then(|value| {
                    (value.is_finite() && value > 0.0 && value <= i64::MAX as f64)
                        .then_some(value as i64)
                })?
            }
            other => other.into_positive_i64()?,
        };
        if numeric < 1_000_000_000_000 {
            numeric.checked_mul(1000)
        } else {
            Some(numeric)
        }
    }
}

fn first_nonempty<const N: usize>(values: [Option<String>; N]) -> Option<String> {
    values.into_iter().find_map(clean_string)
}

fn clean_string(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    })
}

fn max_optional_i64(left: Option<i64>, right: Option<i64>) -> Option<i64> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.max(right)),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}

fn system_time_ms(time: SystemTime) -> Option<i64> {
    let millis = time.duration_since(UNIX_EPOCH).ok()?.as_millis();
    i64::try_from(millis).ok().filter(|value| *value > 0)
}

fn confidence_for_activity(
    last_activity_at_ms: Option<i64>,
    now_ms: Option<i64>,
) -> DataConfidence {
    let (Some(last_activity_at_ms), Some(now_ms)) = (last_activity_at_ms, now_ms) else {
        return DataConfidence::Unknown;
    };
    let future_tolerance_ms = i64::try_from(RECENT_ACTIVITY_AGE.as_millis()).unwrap_or(i64::MAX);
    if last_activity_at_ms > now_ms.saturating_add(future_tolerance_ms) {
        return DataConfidence::Unknown;
    }
    if now_ms.saturating_sub(last_activity_at_ms) <= future_tolerance_ms {
        DataConfidence::Recent
    } else {
        DataConfidence::Stale
    }
}

fn confidence_for_source_activity(
    source: LocalSessionSource,
    last_activity_at_ms: Option<i64>,
    now_ms: Option<i64>,
) -> DataConfidence {
    match source {
        LocalSessionSource::Sessions => confidence_for_activity(last_activity_at_ms, now_ms),
        // An archived rollout can be a useful last-good fallback, but it is no
        // longer evidence of an active Codex session.
        LocalSessionSource::ArchivedSessions => match last_activity_at_ms {
            Some(_) => DataConfidence::Stale,
            None => DataConfidence::Unknown,
        },
    }
}

/// Runs only the two documented read-only Git queries. Both commands share a
/// three-second deadline and use CREATE_NO_WINDOW on Windows.
pub(crate) fn git_project_for_cwd(cwd: &Path) -> Option<GitProject> {
    if !cwd.is_dir() {
        return None;
    }
    let deadline = Instant::now() + GIT_TIMEOUT;
    let root = run_git(cwd, &["rev-parse", "--show-toplevel"], deadline)?;
    let root = clean_string(Some(root))?;
    let repository = Path::new(&root)
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .filter(|name| !name.is_empty())?;
    let branch = run_git(cwd, &["branch", "--show-current"], deadline).and_then(|value| {
        let value = value.trim();
        (!value.is_empty()).then(|| value.to_string())
    });
    Some(GitProject {
        root,
        repository,
        branch,
    })
}

fn run_git(cwd: &Path, args: &[&str], deadline: Instant) -> Option<String> {
    if Instant::now() >= deadline {
        return None;
    }

    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = command.spawn().ok()?;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                std::thread::sleep(remaining.min(Duration::from_millis(20)));
            }
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }

    let mut output = Vec::new();
    child
        .stdout
        .take()?
        .take(MAX_GIT_OUTPUT_BYTES)
        .read_to_end(&mut output)
        .ok()?;
    Some(String::from_utf8_lossy(&output).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempHome {
        path: PathBuf,
    }

    impl TempHome {
        fn new() -> Self {
            let serial = TEMP_COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
            let path = env::temp_dir().join(format!(
                "codex-monitor-session-test-{}-{serial}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create test home");
            Self { path }
        }

        fn dated_session(&self, date: &str, name: &str, lines: &[&str]) -> PathBuf {
            let parts = date.split('-').collect::<Vec<_>>();
            assert_eq!(parts.len(), 3);
            let directory = self
                .path
                .join("sessions")
                .join(parts[0])
                .join(parts[1])
                .join(parts[2]);
            write_jsonl(&directory.join(name), lines)
        }

        fn archived_session(&self, name: &str, lines: &[&str]) -> PathBuf {
            write_jsonl(&self.path.join("archived_sessions").join(name), lines)
        }
    }

    impl Drop for TempHome {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn write_jsonl(path: &Path, lines: &[&str]) -> PathBuf {
        fs::create_dir_all(path.parent().expect("session parent")).expect("create session dir");
        let mut file = File::create(path).expect("create jsonl");
        for line in lines {
            writeln!(file, "{line}").expect("write jsonl");
        }
        path.to_path_buf()
    }

    #[test]
    fn parses_only_safe_projection_and_keeps_first_canonical_id() {
        let home = TempHome::new();
        home.dated_session(
            "2026-08-12",
            "rollout.jsonl",
            &[
                r#"{"timestamp":"2026-08-12T08:00:00Z","type":"session_meta","payload":{"id":"canonical","session_id":"root-session","threadName":"Initial name","cwd":"C:/old","model":"old-model","base_instructions":"must never escape"}}"#,
                r#"{"timestamp":"2026-08-12T08:01:00Z","type":"response_item","payload":{"type":"function_call","name":"secret-tool","arguments":"secret prompt"}}"#,
                r#"{"timestamp":"2026-08-12T08:02:00Z","type":"session_meta","payload":{"id":"must-not-replace","thread_name":"Renamed"}}"#,
                r#"{"timestamp":"2026-08-12T08:03:00Z","type":"turnContext","payload":{"workingDirectory":"C:/new","model":"gpt-new"}}"#,
                r#"{"timestamp":"2026-08-12T08:04:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":120,"cached_input_tokens":20,"output_tokens":30,"reasoning_output_tokens":5},"model_context_window":200000}}}"#,
                r#"{"timestamp":"2026-08-12T08:05:00Z","type":"eventMsg","payload":{"type":"tokenCount","info":{"lastTokenUsage":{"inputTokens":"12","cacheReadInputTokens":2,"outputTokens":3,"reasoningOutputTokens":1},"modelContextWindow":"250000"}}}"#,
            ],
        );

        let provider = LocalSessionProvider::with_codex_home(home.path.clone());
        let snapshot = provider.snapshot().expect("session snapshot");
        assert_eq!(snapshot.thread_id.as_deref(), Some("canonical"));
        assert_eq!(snapshot.thread_name.as_deref(), Some("Renamed"));
        assert_eq!(snapshot.cwd.as_deref(), Some("C:/new"));
        assert_eq!(snapshot.model.as_deref(), Some("gpt-new"));
        assert_eq!(snapshot.model_context_window, Some(250_000));
        assert_eq!(snapshot.source, LocalSessionSource::Sessions);

        let total = snapshot.total_token_usage.expect("total usage");
        assert_eq!(total.total_tokens, Some(150));
        assert_eq!(total.cached_input_tokens, Some(20));
        assert_eq!(total.reasoning_output_tokens, Some(5));
        let last = snapshot.last_token_usage.expect("last usage");
        assert_eq!(last.total_tokens, Some(15));
        assert_eq!(last.cached_input_tokens, Some(2));
    }

    #[test]
    fn zero_context_window_remains_unknown_instead_of_zero() {
        let home = TempHome::new();
        home.dated_session(
            "2026-08-12",
            "zero.jsonl",
            &[r#"{"type":"event_msg","payload":{"type":"token_count","info":{"model_context_window":0}}}"#],
        );

        let snapshot = LocalSessionProvider::with_codex_home(home.path.clone())
            .snapshot()
            .expect("snapshot");
        assert_eq!(snapshot.model_context_window, None);
    }

    #[test]
    fn active_root_precedes_newer_archived_fallback() {
        let home = TempHome::new();
        home.dated_session(
            "2026-08-12",
            "active.jsonl",
            &[r#"{"type":"session_meta","payload":{"id":"active"}}"#],
        );
        std::thread::sleep(Duration::from_millis(30));
        home.archived_session(
            "archived.jsonl",
            &[r#"{"type":"session_meta","payload":{"id":"archived"}}"#],
        );

        let snapshot = LocalSessionProvider::with_codex_home(home.path.clone())
            .snapshot()
            .expect("snapshot");
        assert_eq!(snapshot.thread_id.as_deref(), Some("active"));
        assert_eq!(snapshot.source, LocalSessionSource::Sessions);
    }

    #[test]
    fn archived_root_is_a_stale_fallback_when_no_active_file_exists() {
        let home = TempHome::new();
        home.archived_session(
            "archived.jsonl",
            &[r#"{"type":"session_meta","payload":{"id":"archived"}}"#],
        );

        let snapshot = LocalSessionProvider::with_codex_home(home.path.clone())
            .snapshot()
            .expect("snapshot");
        assert_eq!(snapshot.thread_id.as_deref(), Some("archived"));
        assert_eq!(snapshot.source, LocalSessionSource::ArchivedSessions);
        assert_eq!(snapshot.confidence, DataConfidence::Stale);
    }

    #[test]
    fn ignores_jsonl_outside_the_two_allowed_roots() {
        let home = TempHome::new();
        home.dated_session(
            "2026-08-12",
            "allowed.jsonl",
            &[r#"{"type":"session_meta","payload":{"id":"allowed"}}"#],
        );
        std::thread::sleep(Duration::from_millis(30));
        write_jsonl(
            &home.path.join("other").join("newer.jsonl"),
            &[r#"{"type":"session_meta","payload":{"id":"forbidden"}}"#],
        );
        fs::write(home.path.join("auth.json"), r#"{"access_token":"secret"}"#)
            .expect("write auth fixture");

        let snapshot = LocalSessionProvider::with_codex_home(home.path.clone())
            .snapshot()
            .expect("snapshot");
        assert_eq!(snapshot.thread_id.as_deref(), Some("allowed"));
    }

    #[test]
    fn oversized_lines_are_discarded_and_later_metadata_is_read() {
        let home = TempHome::new();
        let directory = home.path.join("sessions/2026/08/12");
        fs::create_dir_all(&directory).expect("create session dir");
        let path = directory.join("large.jsonl");
        let mut file = File::create(&path).expect("create session");
        let oversized = "x".repeat(MAX_LINE_BYTES + 1);
        writeln!(
            file,
            "{{\"type\":\"response_item\",\"payload\":{{\"content\":\"{oversized}\"}}}}"
        )
        .expect("write oversized line");
        writeln!(
            file,
            "{}",
            r#"{"type":"session_meta","payload":{"sessionId":"safe-id"}}"#
        )
        .expect("write safe line");
        drop(file);

        let snapshot = LocalSessionProvider::with_codex_home(home.path.clone())
            .snapshot()
            .expect("snapshot");
        assert_eq!(snapshot.thread_id.as_deref(), Some("safe-id"));
    }

    #[test]
    fn discovery_is_capped_and_only_uses_recent_date_directories() {
        let home = TempHome::new();
        for day in 1..=9 {
            home.dated_session(
                &format!("2026-08-{day:02}"),
                &format!("day-{day}.jsonl"),
                &[r#"{"type":"session_meta","payload":{"id":"dated"}}"#],
            );
        }
        for index in 0..30 {
            home.archived_session(
                &format!("archive-{index:02}.jsonl"),
                &[r#"{"type":"session_meta","payload":{"id":"archive"}}"#],
            );
        }

        let candidates = discover_candidates(&home.path);
        assert_eq!(candidates.len(), MAX_CANDIDATES);
        assert!(!candidates.iter().any(|candidate| {
            candidate
                .signature
                .path
                .to_string_lossy()
                .contains("2026\\08\\01")
        }));
    }

    #[test]
    fn explicit_refresh_observes_append_while_due_refresh_stays_cached() {
        let home = TempHome::new();
        let path = home.dated_session(
            "2026-08-12",
            "active.jsonl",
            &[r#"{"type":"session_meta","payload":{"id":"id","cwd":"C:/first"}}"#],
        );
        let provider = LocalSessionProvider::with_codex_home(home.path.clone());
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(path)
            .expect("open session for append");
        writeln!(
            file,
            "{}",
            r#"{"type":"turn_context","payload":{"cwd":"C:/second","model":"new"}}"#
        )
        .expect("append turn context");
        drop(file);

        let cached = provider
            .refresh_if_due()
            .expect("cached refresh")
            .expect("snapshot");
        assert_eq!(cached.cwd.as_deref(), Some("C:/first"));
        let refreshed = provider
            .refresh()
            .expect("explicit refresh")
            .expect("snapshot");
        assert_eq!(refreshed.cwd.as_deref(), Some("C:/second"));
        assert_eq!(refreshed.model.as_deref(), Some("new"));
    }

    #[test]
    fn growing_session_reads_only_a_bounded_fingerprint_and_new_bytes() {
        let home = TempHome::new();
        let padding = "x".repeat(64 * 1024);
        let ignored = format!(
            r#"{{"type":"response_item","payload":{{"text":{}}}}}"#,
            serde_json::to_string(&padding).unwrap()
        );
        let path = home.dated_session(
            "2026-08-12",
            "incremental.jsonl",
            &[
                r#"{"type":"session_meta","payload":{"id":"id","cwd":"C:/first"}}"#,
                &ignored,
            ],
        );
        let provider = LocalSessionProvider::with_codex_home(home.path.clone());
        let initial_len = fs::metadata(&path).unwrap().len();
        let before = provider.state.lock().unwrap().total_bytes_read;
        let appended = concat!(
            r#"{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"total_tokens":321},"model_context_window":258400}}}"#,
            "\n"
        );
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(appended.as_bytes())
            .unwrap();

        let snapshot = provider.refresh().unwrap().unwrap();
        let state = provider.state.lock().unwrap();
        let delta = state.total_bytes_read - before;

        assert_eq!(
            snapshot
                .last_token_usage
                .as_ref()
                .and_then(|usage| usage.total_tokens),
            Some(321)
        );
        assert_eq!(snapshot.model_context_window, Some(258_400));
        assert_eq!(
            delta,
            SESSION_PREFIX_FINGERPRINT_BYTES + appended.len() as u64
        );
        assert!(delta < initial_len);
    }

    #[test]
    fn incomplete_tail_is_cached_until_the_appended_line_finishes() {
        let home = TempHome::new();
        let path = home.dated_session(
            "2026-08-12",
            "partial.jsonl",
            &[r#"{"type":"session_meta","payload":{"id":"id","cwd":"C:/first"}}"#],
        );
        let provider = LocalSessionProvider::with_codex_home(home.path.clone());
        let line = r#"{"type":"turn_context","payload":{"cwd":"C:/second","model":"new"}}"#;
        let split = line.len() / 2;
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(&line.as_bytes()[..split]).unwrap();
        drop(file);

        let incomplete = provider.refresh().unwrap().unwrap();
        assert_eq!(incomplete.cwd.as_deref(), Some("C:/first"));
        assert!(!provider
            .state
            .lock()
            .unwrap()
            .parse_cache
            .as_ref()
            .unwrap()
            .partial_tail
            .is_empty());

        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(&line.as_bytes()[split..]).unwrap();
        file.write_all(b"\n").unwrap();
        drop(file);

        let completed = provider.refresh().unwrap().unwrap();
        assert_eq!(completed.cwd.as_deref(), Some("C:/second"));
        assert_eq!(completed.model.as_deref(), Some("new"));
        assert!(provider
            .state
            .lock()
            .unwrap()
            .parse_cache
            .as_ref()
            .unwrap()
            .partial_tail
            .is_empty());
    }

    #[test]
    fn truncating_the_selected_file_discards_incremental_state() {
        let home = TempHome::new();
        let old_padding = "x".repeat(8 * 1024);
        let old = format!(
            r#"{{"type":"session_meta","payload":{{"id":"old","cwd":{}}}}}"#,
            serde_json::to_string(&old_padding).unwrap()
        );
        let path = home.dated_session("2026-08-12", "truncate.jsonl", &[&old]);
        let provider = LocalSessionProvider::with_codex_home(home.path.clone());
        assert_eq!(
            provider.snapshot().unwrap().thread_id.as_deref(),
            Some("old")
        );

        write_jsonl(
            &path,
            &[r#"{"type":"session_meta","payload":{"id":"new","cwd":"C:/new"}}"#],
        );
        let refreshed = provider.refresh().unwrap().unwrap();

        assert_eq!(refreshed.thread_id.as_deref(), Some("new"));
        assert_eq!(refreshed.cwd.as_deref(), Some("C:/new"));
    }

    #[test]
    fn bounded_reader_never_returns_an_oversized_line() {
        let input = format!("{}\nsmall\n", "x".repeat(MAX_LINE_BYTES + 1));
        let mut reader = BufReader::new(input.as_bytes());
        let mut output = Vec::new();
        assert_eq!(
            read_bounded_line(&mut reader, &mut output).unwrap(),
            Some(false)
        );
        assert!(output.is_empty());
        assert_eq!(
            read_bounded_line(&mut reader, &mut output).unwrap(),
            Some(true)
        );
        assert_eq!(output, b"small");
    }

    #[test]
    fn missing_directory_is_not_a_git_project() {
        let home = TempHome::new();
        assert!(git_project_for_cwd(&home.path.join("missing")).is_none());
    }

    #[test]
    #[ignore = "reads only the safe projection of the current local Codex session"]
    fn live_local_session_projection_smoke_test() {
        if std::env::var("CODEX_MONITOR_LIVE_TEST").as_deref() != Ok("1") {
            return;
        }
        let provider = LocalSessionProvider::new();
        let snapshot = provider.snapshot().expect("local session projection");
        let source = match snapshot.source {
            LocalSessionSource::Sessions => "sessions",
            LocalSessionSource::ArchivedSessions => "archived_sessions",
        };
        println!("LIVE_SESSION_SOURCE={source}");
        println!("LIVE_THREAD_ID_AVAILABLE={}", snapshot.thread_id.is_some());
        println!("LIVE_CWD_AVAILABLE={}", snapshot.cwd.is_some());
        println!(
            "LIVE_MODEL={}",
            snapshot.model.as_deref().unwrap_or("unknown")
        );
        println!("LIVE_CONTEXT_CONFIDENCE={:?}", snapshot.confidence);
        println!(
            "LIVE_CONTEXT_TOTAL={}",
            snapshot
                .total_token_usage
                .as_ref()
                .and_then(|usage| usage.total_tokens)
                .map_or_else(|| "null".to_string(), |value| value.to_string())
        );
        println!(
            "LIVE_CONTEXT_LAST={}",
            snapshot
                .last_token_usage
                .as_ref()
                .and_then(|usage| usage.total_tokens)
                .map_or_else(|| "null".to_string(), |value| value.to_string())
        );
        println!(
            "LIVE_CONTEXT_WINDOW={}",
            snapshot
                .model_context_window
                .map_or_else(|| "null".to_string(), |value| value.to_string())
        );
        if let Some(cwd) = snapshot.cwd.as_deref() {
            if let Some(project) = git_project_for_cwd(Path::new(cwd)) {
                println!("LIVE_GIT_REPOSITORY={}", project.repository);
                println!(
                    "LIVE_GIT_BRANCH={}",
                    project.branch.as_deref().unwrap_or("detached")
                );
            }
        }
    }
}
