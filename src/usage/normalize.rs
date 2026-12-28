//! Read only the accounting subset of rust-v0.180.0 JSONL envelopes.

use std::borrow::Cow;
use std::fmt;
use std::marker::PhantomData;

use jiff::Timestamp;
use serde::de::value::MapAccessDeserializer;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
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
    #[serde(deserialize_with = "named_fields")]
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

// Derived structs also accept positional arrays. Hand the original map to Serde so
// escaped names, duplicates and borrowed strings retain their usual semantics.
fn named_fields<'de, D: Deserializer<'de>, T: Deserialize<'de>>(input: D) -> Result<T, D::Error> {
    struct Fields<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Fields<T> {
        type Value = T;

        fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
            out.write_str("a JSON object")
        }

        fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<T, M::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }

    input.deserialize_map(Fields(PhantomData))
}

fn envelope(bytes: &[u8]) -> Option<Envelope<'_>> {
    let mut input = serde_json::Deserializer::from_slice(bytes);
    let value = named_fields(&mut input).ok()?;
    input.end().ok()?;
    Some(value)
}

fn object<'a, T: Deserialize<'a>>(raw: &'a RawValue) -> Option<T> {
    // RawValue already delimits one complete, UTF-8 checked value.
    named_fields(&mut serde_json::Deserializer::from_str(raw.get())).ok()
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

    let Some(line) = envelope(bytes) else {
        batch.issues.push(Issue::new(Gap::InvalidRecord, None));
        return;
    };

    match line.kind.as_ref() {
        "token_usage_record" => {
            let at = timestamp(line.timestamp);
            let record = line.payload.and_then(object);
            match (at, record) {
                (Some(at_ms), Some(record)) => admit(record, at_ms, owner, keys, batch),
                _ if line
                    .payload
                    .is_some_and(|payload| inherited(payload, owner)) => {}
                _ => batch.issues.push(Issue::new(Gap::InvalidRecord, at)),
            }
        }
        "event_msg" => {
            if let Some(event) = line.payload.and_then(object) {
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

    object::<Identity<'_>>(payload)
        .is_some_and(|id| uuid(&id.thread_id) && !owner.eq_ignore_ascii_case(&id.thread_id))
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
    let legacy = event.kind == "token_count";
    let evidence = if legacy {
        [event.info, None]
    } else {
        [event.token_usage, event.usage]
    };
    if evidence.iter().all(Option::is_none) {
        return;
    }

    // Only the presence of a diagnostic object matters. Never decode its counters.
    let at_ms = timestamp(raw_time);
    if evidence
        .into_iter()
        .flatten()
        .any(|v| !v.get().starts_with('{'))
    {
        batch.issues.push(Issue::new(Gap::InvalidRecord, at_ms));
    } else if legacy {
        batch.issues.push(Issue::new(Gap::Legacy, at_ms));
    } else {
        let reference = event
            .response_id
            .filter(|id| !id.0.trim().is_empty())
            .map(|id| keys.response(&id.0));
        batch.issues.push(Issue {
            reason: Gap::Unmatched,
            at_ms,
            reference,
        });
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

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

    fn invalid_record(row: &str) -> Issue {
        let batch = parse(row);
        assert!(batch.facts.is_empty());
        assert_eq!(batch.issues.len(), 1);
        let issue = batch.issues[0];
        assert_eq!(issue.reason, Gap::InvalidRecord);
        assert!(issue.reference.is_none());
        issue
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
    fn positional_arrays_cannot_supply_facts_ownership_or_diagnostics() {
        let line = SAMPLE.lines().next().unwrap();
        let mut envelope: Value = serde_json::from_str(line).unwrap();
        let mut record = envelope["payload"].take();
        let at = Some(parse(line).facts[0].at_ms);
        let array = json!(["token_usage_record", envelope["timestamp"], record]);
        assert_eq!(invalid_record(&array.to_string()).at_ms, None);

        let positional = json!([OWNER, "response", "gpt-6-sol", record["usage"]]);
        record["usage"] = json!([12000, 4000, 7000, 2600, 600, 14600]);
        // A one-element sequence used to pass the fallback check for an inherited record.
        let foreign = json!(["21111111-0000-7000-a000-123456789abc"]);
        for payload in [positional, record, foreign] {
            envelope["payload"] = payload;
            assert_eq!(invalid_record(&envelope.to_string()).at_ms, at);
        }

        envelope["type"] = json!("event_msg");
        for payload in [
            json!(["token_count", {}, null, null, null]),
            json!(["raw_response_completed", null, {}, null, "response"]),
            json!({"type": "token_count", "info": []}),
            json!({"type": "raw_response_completed", "token_usage": []}),
            json!({"type": "other", "usage": [], "response_id": "response"}),
        ] {
            envelope["payload"] = payload;
            assert_eq!(invalid_record(&envelope.to_string()).at_ms, at);
        }
    }

    #[test]
    fn missing_and_duplicate_required_fields_leave_a_gap() {
        let line = SAMPLE.lines().next().unwrap();
        let event = SAMPLE.lines().nth(3).unwrap();
        for (row, name) in [
            (line, "type"),
            (line, "timestamp"),
            (line, "payload"),
            (line, "thread_id"),
            (line, "response_id"),
            (line, "usage"),
            (line, "input_tokens"),
            (line, "reasoning_output_tokens"),
            (event, "type"),
        ] {
            // Use the last match to reach the event's own type. Splice raw JSON so a
            // duplicate cannot disappear into a map before the decoder sees it.
            let key = format!(r#""{name}":"#);
            let (prefix, rest) = row.rsplit_once(&key).unwrap();
            let mut input = serde_json::Deserializer::from_str(rest);
            let value = <&RawValue>::deserialize(&mut input).unwrap().get();
            invalid_record(&format!(r#"{prefix}"unknown":{rest}"#));
            invalid_record(&format!("{prefix}{key}{value},{key}{rest}"));
        }

        let ambiguous = line.replace(
            r#""thread_id":"#,
            r#""thr\u0065ad_id":"21111111-0000-7000-a000-123456789abc","thread_id":"#,
        );
        invalid_record(&ambiguous);
        invalid_record(&format!("{line} {{}}"));
    }

    #[test]
    fn unrelated_arrays_and_absent_diagnostics_are_ignored() {
        let batch = parse(
            r#"{"type":"response_item","payload":[{"usage":[1,2,3]}]}
               {"type":"event_msg","payload":{"type":"other","info":[]}}
               {"type":"event_msg","payload":{"type":"token_count","info":null}}"#,
        );

        assert!(batch.facts.is_empty() && batch.issues.is_empty());
    }

    #[test]
    fn extra_members_and_escaped_field_names_preserve_evidence() {
        let original = parse(SAMPLE);
        let extended = SAMPLE
            .replace('{', r#"{"extra":[{},null],"#)
            .replace(r#""type""#, r#""\u0074ype""#)
            .replace("payload", r#"p\u0061yload"#)
            .replace("thread_id", r#"thr\u0065ad_id"#)
            .replace("usage", r#"\u0075sage"#)
            .replace("tokens", r#"\u0074okens"#)
            .replace("info", r#"inf\u006f"#);
        let decoded = parse(&extended);

        assert!(decoded.facts == original.facts);
        assert_eq!(decoded.issues.len(), original.issues.len());
        for (actual, expected) in decoded.issues.iter().zip(original.issues) {
            assert_eq!(actual.reason, expected.reason);
            assert_eq!(actual.at_ms, expected.at_ms);
            assert_eq!(actual.reference, expected.reference);
        }
    }

    #[test]
    fn unescaped_identifiers_borrow_the_bounded_input_frame() {
        let line = SAMPLE.lines().next().unwrap();
        let envelope = envelope(line.as_bytes()).unwrap();
        let payload = envelope.payload.unwrap();

        let record: Record<'_> = object(payload).unwrap();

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
