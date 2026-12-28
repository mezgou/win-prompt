//! Read only the accounting subset of rust-v0.180.0 JSONL envelopes.

use std::borrow::Cow;

use jiff::Timestamp;
use serde::Deserialize;
use serde_json::value::RawValue;

use super::Keys;
use super::discover::uuid;
use crate::domain::usage::{Batch, Counters, Fact, Gap, Issue};

/// Borrow canonical text, but compare the decoded value when JSON uses escape sequences.
#[derive(Deserialize)]
struct Text<'a>(#[serde(borrow)] Cow<'a, str>);

#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow)]
    timestamp: Option<Text<'a>>,
    #[serde(borrow)]
    payload: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Record<'a> {
    #[serde(borrow)]
    thread_id: Cow<'a, str>,
    #[serde(borrow)]
    response_id: Cow<'a, str>,
    #[serde(borrow)]
    model: Option<Text<'a>>,
    usage: Usage,
}

#[derive(Deserialize)]
struct Usage {
    input_tokens: u64,
    cached_input_tokens: u64,
    #[serde(default)]
    cache_write_input_tokens: u64,
    output_tokens: u64,
    reasoning_output_tokens: u64,
    total_tokens: u64,
}

impl From<Usage> for Counters {
    fn from(raw: Usage) -> Self {
        Self {
            input: raw.input_tokens,
            reads: raw.cached_input_tokens,
            writes: raw.cache_write_input_tokens,
            output: raw.output_tokens,
            reasoning: raw.reasoning_output_tokens,
            total: raw.total_tokens,
        }
    }
}

#[derive(Deserialize)]
struct Event<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow)]
    info: Option<&'a RawValue>,
    #[serde(borrow)]
    token_usage: Option<&'a RawValue>,
    #[serde(borrow)]
    usage: Option<&'a RawValue>,
    #[serde(borrow)]
    response_id: Option<Text<'a>>,
}

fn timestamp(value: Option<Text<'_>>) -> Option<i64> {
    let text = value?.0;
    // The pinned recorder emits clock seconds in 00..=59. Jiff would fold 60 into 59.
    let bytes = text.as_bytes();
    if !text.ends_with('Z')
        || bytes.get(10) != Some(&b'T')
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
        || *bytes.get(17)? > b'5'
    {
        return None;
    }

    let millis = text.parse::<Timestamp>().ok()?.as_millisecond();
    (millis >= 0).then_some(millis)
}

pub(super) fn observe(bytes: &[u8], owner: &str, keys: &Keys, batch: &mut Batch) {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return;
    }

    let Ok(line) = serde_json::from_slice::<Envelope<'_>>(bytes) else {
        batch.issues.push(Issue::new(Gap::InvalidRecord, None));
        return;
    };

    match line.kind.as_ref() {
        "token_usage_record" => {
            let at = timestamp(line.timestamp);
            let record = line
                .payload
                .and_then(|p| serde_json::from_str(p.get()).ok());
            match (at, record) {
                (Some(at_ms), Some(record)) => admit(record, at_ms, owner, keys, batch),
                _ if line
                    .payload
                    .is_some_and(|payload| inherited(payload, owner)) => {}
                _ => batch.issues.push(Issue::new(Gap::InvalidRecord, at)),
            }
        }
        "event_msg" => {
            let event: Option<Event<'_>> = line
                .payload
                .and_then(|p| serde_json::from_str(p.get()).ok());
            if let Some(event) = event {
                diagnostic(event, line.timestamp, keys, batch);
            } else {
                batch
                    .issues
                    .push(Issue::new(Gap::InvalidRecord, timestamp(line.timestamp)));
            }
        }
        kind if kind.contains("usage") || kind == "token_count" => {
            batch
                .issues
                .push(Issue::new(Gap::InvalidRecord, timestamp(line.timestamp)));
        }
        // Never recurse into snapshots, tool payloads or inherited history.
        _ => {}
    }
}

/// An incompatible inherited record belongs to its original thread, even if its usage is malformed.
fn inherited(payload: &RawValue, owner: &str) -> bool {
    #[derive(Deserialize)]
    struct Identity<'a> {
        #[serde(borrow)]
        thread_id: Cow<'a, str>,
    }

    serde_json::from_str::<Identity<'_>>(payload.get())
        .is_ok_and(|id| uuid(&id.thread_id) && !owner.eq_ignore_ascii_case(&id.thread_id))
}

fn admit(record: Record<'_>, at_ms: i64, owner: &str, keys: &Keys, batch: &mut Batch) {
    if !uuid(&record.thread_id) {
        batch
            .issues
            .push(Issue::new(Gap::InvalidRecord, Some(at_ms)));
        return;
    }
    if !owner.eq_ignore_ascii_case(&record.thread_id) {
        return;
    }

    let counts = Counters::from(record.usage);
    if !counts.valid() || record.response_id.trim().is_empty() {
        batch
            .issues
            .push(Issue::new(Gap::InvalidRecord, Some(at_ms)));
        return;
    }

    batch.facts.push(Fact {
        response: keys.response(&record.response_id),
        at_ms,
        model: keys.model(record.model.as_ref().map_or("", |id| id.0.as_ref())),
        counts,
    });
}

fn diagnostic(event: Event<'_>, raw_time: Option<Text<'_>>, keys: &Keys, batch: &mut Batch) {
    if event.kind == "token_count" {
        if event.info.is_some() {
            batch
                .issues
                .push(Issue::new(Gap::Legacy, timestamp(raw_time)));
        }
    } else if event.token_usage.is_some() || event.usage.is_some() {
        let reference = event
            .response_id
            .filter(|id| !id.0.trim().is_empty())
            .map(|id| keys.response(&id.0));
        batch.issues.push(Issue {
            reason: Gap::Unmatched,
            at_ms: timestamp(raw_time),
            reference,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: &str = "11111111-0000-7000-a000-123456789abc";
    const SAMPLE: &str = include_str!("../../tests/fixtures/rollout-0.180.0.jsonl");

    fn parse(text: &str) -> Batch {
        let keys = Keys::new([2; 32], &[1; 24], b"scope");
        let mut batch = Batch::default();
        for line in text.lines() {
            observe(line.as_bytes(), OWNER, &keys, &mut batch);
        }

        batch
    }

    #[test]
    fn skip_snapshots_and_cross_thread_history() {
        let sample = parse(SAMPLE);

        assert_eq!(sample.facts.len(), 1);
        assert_eq!(sample.facts[0].counts.total, 14_600);
        assert_eq!(sample.issues.len(), 2);
        assert_eq!(sample.issues[0].reason, Gap::Legacy);
        assert_eq!(sample.issues[1].reason, Gap::Unmatched);
        assert_eq!(sample.issues[1].reference, Some(sample.facts[0].response));
    }

    #[test]
    fn unescaped_identifiers_borrow_the_bounded_input_frame() {
        let line = SAMPLE.lines().next().unwrap();
        let envelope: Envelope<'_> = serde_json::from_str(line).unwrap();
        let payload = envelope.payload.unwrap().get();

        let record: Record<'_> = serde_json::from_str(payload).unwrap();

        assert!(matches!(envelope.kind, Cow::Borrowed(_)));
        assert!(matches!(record.thread_id, Cow::Borrowed(_)));
        assert!(matches!(record.response_id, Cow::Borrowed(_)));
        assert!(matches!(record.model.unwrap().0, Cow::Borrowed(_)));
    }

    #[test]
    fn only_omitted_compatible_writes_default_to_zero() {
        let text = SAMPLE.lines().next().unwrap();
        let zero = parse(&text.replace("\"cache_write_input_tokens\":7000,", ""));

        assert_eq!(zero.facts[0].counts.writes, 0);
        for (old, bad) in [
            (":7000,", ":null,"),
            (":4000,", ":-1,"),
            (":7000,", ":9000,"),
            (":600,", ":3000,"),
            ("14600", "14601"),
            ("14600", "14.6e3"),
            ("resp_PRIVATE_SENTINEL", " "),
            ("\"response_id\":\"resp_PRIVATE_SENTINEL\",", ""),
            ("\"resp_PRIVATE_SENTINEL\"", "null"),
            ("2026-12-27", "2026-02-31"),
            ("01:00:00.001", "01:00:60.001"),
            ("\"output_tokens\":2600,", ""),
            ("\"cached_input_tokens\":4000,", ""),
        ] {
            let invalid = parse(&text.replace(old, bad));
            assert!(
                invalid.facts.is_empty(),
                "expected rejection of {old} -> {bad}"
            );
            assert_eq!(invalid.issues[0].reason, Gap::InvalidRecord);
        }
    }
}
