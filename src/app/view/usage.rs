//! English local usage copy derived from a single calendar and history observation.

use crate::domain::period::Period;
use crate::domain::usage::{Gap, Totals, UsageSnapshot};

pub(crate) fn exact(tokens: u64) -> String {
    grouped(u128::from(tokens))
}

fn grouped(value: u128) -> String {
    let mut digits = value.to_string();
    let mut end = digits.len();
    while end > 3 {
        end -= 3;
        digits.insert(end, ',');
    }

    digits
}

/// Round without adding a half unit to a potentially maximal amount.
fn nearest_even(value: u128, divisor: u128) -> u128 {
    let whole = value / divisor;
    let remainder = value % divisor;
    let distance = divisor - remainder;

    whole + u128::from(remainder > distance || (remainder == distance && whole % 2 == 1))
}

pub(crate) fn compact(tokens: u64) -> String {
    if tokens < 1_000 {
        return tokens.to_string();
    }

    // The divisor counts tokens per hundredth of the current unit.
    let mut divisor = 10;
    let mut suffix = 'K';
    let mut scaled = nearest_even(u128::from(tokens), divisor);
    for next in ['M', 'B', 'T'] {
        if scaled < 100_000 {
            break;
        }

        divisor *= 1_000;
        suffix = next;
        scaled = nearest_even(u128::from(tokens), divisor);
    }

    let whole = grouped(scaled / 100);
    match scaled % 100 {
        0 => format!("{whole}{suffix}"),
        n if n.is_multiple_of(10) => format!("{whole}.{}{suffix}", n / 10),
        n => format!("{whole}.{n:02}{suffix}"),
    }
}

pub(crate) fn cost(trillionths: u128) -> String {
    const CENT: u128 = 10_000_000_000;

    if trillionths > 0 && trillionths < CENT {
        return "< $0.01".to_owned();
    }

    let cents = nearest_even(trillionths, CENT);
    format!("≈ ${}.{:02}", grouped(cents / 100), cents % 100)
}

/// Use the inclusive local dates captured by the worker, even after a clock change.
pub(crate) fn period_dates(snapshot: &UsageSnapshot) -> String {
    let (start, end) = (snapshot.start, snapshot.end);
    if start == end {
        return start.strftime("%b %-d, %Y").to_string();
    }

    if start.year() != end.year() {
        let first = start.strftime("%b %-d, %Y");
        let last = end.strftime("%b %-d, %Y");
        return format!("{first} – {last}");
    }

    let first = start.strftime("%b %-d");
    if start.month() == end.month() {
        format!("{first}–{}", end.strftime("%-d, %Y"))
    } else {
        format!("{first} – {}", end.strftime("%b %-d, %Y"))
    }
}

fn qualified(partial: bool, value: String) -> String {
    if partial {
        format!("Partial · {value}")
    } else {
        value
    }
}

fn token_count(tokens: u64) -> String {
    if tokens == 1 {
        "1 token".to_owned()
    } else {
        format!("{} tokens", exact(tokens))
    }
}

fn coverage(totals: Totals) -> String {
    if totals.tokens == 0 {
        return "No tokens observed".to_owned();
    }

    format!(
        "Priced {} of {}",
        exact(totals.priced_tokens),
        token_count(totals.tokens)
    )
}

fn gap_reason(gap: Gap) -> &'static str {
    match gap {
        Gap::Missing => "No history folder is available.",
        Gap::Unreadable => "Some history could not be read.",
        Gap::InvalidRecord => "Some records were invalid.",
        Gap::Oversize => "A record exceeded the size limit.",
        Gap::Legacy => "Older records lack per-response usage.",
        Gap::Unmatched => "Some usage lacks a matching response.",
        Gap::Archive => "An archive could not be read in full.",
        Gap::PendingLine => "Waiting for a record to finish.",
        Gap::Attribution => "Some copies have different timestamps.",
        Gap::Conflict => "Conflicting responses were excluded.",
        Gap::Overflow => "A total exceeded the supported range.",
    }
}

/// Keep both section labels stable so token and price actions can focus their own row.
pub(crate) fn breakdown(snapshot: &UsageSnapshot) -> Vec<(String, String)> {
    let period = match snapshot.period {
        Period::Today => "Today",
        Period::SevenDays => "7 days",
        Period::ThisMonth => "This month",
    };
    let mut rows = Vec::with_capacity(15 + snapshot.gaps.len());
    let mut row = |label: &str, value: String| rows.push((label.to_owned(), value));
    row(period, period_dates(snapshot));

    let partial = snapshot.partial_history();
    if let Some(totals) = snapshot.totals {
        row(
            "Tokens · This PC",
            qualified(partial, token_count(totals.tokens)),
        );
        row("Ordinary input", exact(totals.ordinary_input));
        row("Cache reads", exact(totals.cache_reads));
        row("Cache writes", exact(totals.cache_writes));
        row("Output", exact(totals.output));
        row("Reasoning in output", exact(totals.reasoning));

        if let Some(amount) = totals.trillionths {
            let estimate = qualified(partial || snapshot.partial_pricing(), cost(amount));
            row("API equivalent", estimate);
            row("Pricing", coverage(totals));
        } else {
            row("API equivalent", "—".to_owned());
            row("Pricing", "Pricing unavailable".to_owned());
        }
    } else {
        row("Tokens · This PC", "—".to_owned());
        row("API equivalent", "—".to_owned());
    }

    if snapshot.indexing {
        row("History", "Indexing history…".to_owned());
    }
    for &gap in &snapshot.gaps {
        row("History", gap_reason(gap).to_owned());
    }

    row("Rate catalog", snapshot.catalog_date.to_owned());
    if let Some(totals) = snapshot.totals.filter(|t| t.trillionths.is_some()) {
        row(
            "Estimate",
            "Estimated at standard API text rates. Your actual charges may differ.".to_owned(),
        );
        if totals.cache_writes > 0 {
            row(
                "Write rate",
                "Uses the 30-minute cache write rate where applicable.".to_owned(),
            );
        }
    }

    row(
        "Scope",
        "Includes available Codex history on this PC across accounts using the selected folder."
            .to_owned(),
    );

    rows
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    fn sample() -> UsageSnapshot {
        UsageSnapshot {
            period: Period::Today,
            start: date(2026, 12, 27),
            end: date(2026, 12, 27),
            cutoff_ms: 1_798_365_600_000,
            totals: Some(Totals {
                ordinary_input: 1_000,
                cache_reads: 4_000,
                cache_writes: 7_000,
                output: 2_600,
                reasoning: 600,
                tokens: 14_600,
                priced_tokens: 14_600,
                trillionths: Some(46_300_000_000),
            }),
            gaps: Vec::new(),
            indexing: false,
            catalog_date: "2026-12-27",
        }
    }

    fn value<'a>(rows: &'a [(String, String)], name: &str) -> &'a str {
        &rows.iter().find(|r| r.0 == name).unwrap().1
    }

    #[test]
    fn exact_counts_preserve_every_digit() {
        assert_eq!(exact(0), "0");
        assert_eq!(exact(999), "999");
        assert_eq!(exact(1_000), "1,000");
        assert_eq!(exact(1_240_000), "1,240,000");
        assert_eq!(exact(u64::MAX), "18,446,744,073,709,551,615");
    }

    #[test]
    fn compact_counts_promote_rounded_thousands_without_losing_precision() {
        for (tokens, expected) in [
            (0, "0"),
            (999, "999"),
            (1_000, "1K"),
            (1_005, "1K"),
            (1_006, "1.01K"),
            (1_015, "1.02K"),
            (1_100, "1.1K"),
            (999_994, "999.99K"),
            (999_995, "1M"),
            (1_240_000, "1.24M"),
            (999_994_999, "999.99M"),
            (999_995_000, "1B"),
            (999_994_999_999, "999.99B"),
            (999_995_000_000, "1T"),
            (999_995_000_000_000, "1,000T"),
            (u64::MAX, "18,446,744.07T"),
        ] {
            assert_eq!(compact(tokens), expected, "{tokens}");
        }
    }

    #[test]
    fn usd_rounds_the_sum_once_and_keeps_positive_subcent_values_visible() {
        for (amount, expected) in [
            (0, "≈ $0.00"),
            (1, "< $0.01"),
            (9_999_999_999, "< $0.01"),
            (10_000_000_000, "≈ $0.01"),
            (14_999_999_999, "≈ $0.01"),
            (15_000_000_000, "≈ $0.02"),
            (25_000_000_000, "≈ $0.02"),
            (25_000_000_001, "≈ $0.03"),
            (46_300_000_000, "≈ $0.05"),
            (92_600_000_000, "≈ $0.09"),
            (999_995_000_000_000, "≈ $1,000.00"),
            (u128::MAX, "≈ $340,282,366,920,938,463,463,374,607.43"),
        ] {
            assert_eq!(cost(amount), expected, "{amount}");
        }
    }

    #[test]
    fn dates_and_period_come_from_the_same_snapshot() {
        let mut snapshot = sample();
        snapshot.period = Period::SevenDays;
        snapshot.start = date(2026, 12, 21);

        let rows = breakdown(&snapshot);

        assert_eq!(value(&rows, "7 days"), "Dec 21–27, 2026");

        snapshot.end = date(2027, 1, 2);
        snapshot.start = date(2026, 12, 27);
        assert_eq!(period_dates(&snapshot), "Dec 27, 2026 – Jan 2, 2027");

        snapshot.end = date(2024, 3, 6);
        snapshot.start = date(2024, 2, 29);
        assert_eq!(period_dates(&snapshot), "Feb 29 – Mar 6, 2024");

        snapshot.period = Period::ThisMonth;
        snapshot.start = date(2024, 3, 1);
        assert_eq!(value(&breakdown(&snapshot), "This month"), "Mar 1–6, 2024");
    }

    #[test]
    fn local_counts_describe_the_folder_and_distinguish_additive_rows_from_reasoning() {
        let rows = breakdown(&sample());

        assert_eq!(value(&rows, "Today"), "Dec 27, 2026");
        assert_eq!(value(&rows, "Tokens · This PC"), "14,600 tokens");
        assert_eq!(value(&rows, "Ordinary input"), "1,000");
        assert_eq!(value(&rows, "Cache reads"), "4,000");
        assert_eq!(value(&rows, "Cache writes"), "7,000");
        assert_eq!(value(&rows, "Output"), "2,600");
        assert_eq!(value(&rows, "Reasoning in output"), "600");
        assert_eq!(value(&rows, "API equivalent"), "≈ $0.05");
        assert_eq!(value(&rows, "Pricing"), "Priced 14,600 of 14,600 tokens");
        assert_eq!(value(&rows, "Rate catalog"), "2026-12-27");
        assert!(value(&rows, "Write rate").contains("30-minute"));
        assert_eq!(
            value(&rows, "Estimate"),
            "Estimated at standard API text rates. Your actual charges may differ."
        );
        assert_eq!(
            value(&rows, "Scope"),
            "Includes available Codex history on this PC across accounts using the selected folder."
        );
    }

    #[test]
    fn missing_prices_do_not_mark_valid_tokens_partial() {
        let mut snapshot = sample();
        snapshot.totals = Some(Totals {
            ordinary_input: 1_240_000,
            tokens: 1_240_000,
            priced_tokens: 900_000,
            trillionths: Some(9_150_000_000_000),
            ..Totals::default()
        });

        let rows = breakdown(&snapshot);

        assert_eq!(value(&rows, "Tokens · This PC"), "1,240,000 tokens");
        assert_eq!(value(&rows, "API equivalent"), "Partial · ≈ $9.15");
        assert_eq!(
            value(&rows, "Pricing"),
            "Priced 900,000 of 1,240,000 tokens"
        );
        assert!(!rows.iter().any(|r| r.0 == "Write rate"));

        snapshot.totals = Some(Totals {
            tokens: 1,
            output: 1,
            ..Totals::default()
        });

        let rows = breakdown(&snapshot);

        assert_eq!(value(&rows, "Tokens · This PC"), "1 token");
        assert_eq!(value(&rows, "API equivalent"), "—");
        assert_eq!(value(&rows, "Pricing"), "Pricing unavailable");
        assert!(!rows.iter().any(|r| r.0 == "Estimate"));
    }

    #[test]
    fn incomplete_history_qualifies_both_totals_and_reports_every_gap() {
        let mut snapshot = sample();
        snapshot.indexing = true;
        snapshot.gaps = vec![Gap::Unreadable, Gap::PendingLine];

        let rows = breakdown(&snapshot);

        assert_eq!(value(&rows, "Tokens · This PC"), "Partial · 14,600 tokens");
        assert_eq!(value(&rows, "API equivalent"), "Partial · ≈ $0.05");
        assert_eq!(value(&rows, "History"), "Indexing history…");
        assert!(
            rows.iter()
                .any(|r| r.1 == "Some history could not be read.")
        );
        assert!(
            rows.iter()
                .any(|r| r.1 == "Waiting for a record to finish.")
        );
    }

    #[test]
    fn unknown_and_overflow_have_no_fabricated_zero_or_categories() {
        let mut snapshot = sample();
        snapshot.totals = None;
        snapshot.gaps = vec![Gap::Overflow];

        let rows = breakdown(&snapshot);

        assert_eq!(value(&rows, "Tokens · This PC"), "—");
        assert_eq!(value(&rows, "API equivalent"), "—");
        assert_eq!(
            value(&rows, "History"),
            "A total exceeded the supported range."
        );
        assert!(!rows.iter().any(|r| r.0 == "Ordinary input"));

        snapshot.gaps.clear();
        snapshot.totals = Some(Totals {
            trillionths: Some(0),
            ..Totals::default()
        });

        let rows = breakdown(&snapshot);

        assert_eq!(value(&rows, "Tokens · This PC"), "0 tokens");
        assert_eq!(value(&rows, "API equivalent"), "≈ $0.00");
        assert_eq!(value(&rows, "Pricing"), "No tokens observed");
    }

    #[test]
    fn indexing_without_an_observation_has_no_totals_or_price_claim() {
        let mut snapshot = sample();
        snapshot.indexing = true;
        snapshot.totals = None;

        let rows = breakdown(&snapshot);

        assert_eq!(value(&rows, "Tokens · This PC"), "—");
        assert_eq!(value(&rows, "API equivalent"), "—");
        assert_eq!(value(&rows, "History"), "Indexing history…");
        assert!(!rows.iter().any(|r| r.0 == "Pricing" || r.0 == "Estimate"));
    }
}
