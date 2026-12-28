//! Decode the bundled Standard price reference once per worker, never from the network.

use std::collections::HashMap;

use jiff::Timestamp;
use jiff::civil::Date;
use serde::Deserialize;

use super::Keys;
use crate::domain::pricing::{Catalog, Price, Rates};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Table<'a> {
    schema: u32,
    date: &'a str,
    unit: &'a str,
    write_minutes: u32,
    long_above_input: u64,
    sources: Vec<&'a str>,
    models: Vec<Entry<'a>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry<'a> {
    names: Vec<&'a str>,
    from: &'a str,
    before: Option<&'a str>,
    normal: Category,
    long: Option<Category>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
struct Category {
    input: u64,
    read: Option<u64>,
    write: Option<u64>,
    output: u64,
}

impl Category {
    fn rates(self) -> Option<Rates> {
        if self.input == 0 || self.output == 0 || self.read == Some(0) || self.write == Some(0) {
            return None;
        }

        Some(Rates {
            input: self.input,
            read: self.read,
            write: self.write,
            output: self.output,
        })
    }
}

pub(crate) fn load(keys: &Keys) -> Option<Catalog> {
    let data = include_str!("../../resources/pricing/standard.json");
    validate(keys, serde_json::from_str(data).ok()?)
}

fn utc(value: &str) -> Option<i64> {
    if !value.ends_with('Z') {
        return None;
    }

    Some(value.parse::<Timestamp>().ok()?.as_millisecond())
}

fn validate(keys: &Keys, table: Table<'static>) -> Option<Catalog> {
    if table.schema != 1
        || table.date.parse::<Date>().is_err()
        || table.unit != "microdollars per million text tokens"
        || table.write_minutes != 30
        || table.long_above_input == 0
        || table.models.is_empty()
        || table.sources.is_empty()
        || table
            .sources
            .iter()
            .any(|s| !s.starts_with("https://developers.openai.com/"))
    {
        return None;
    }

    let mut prices: HashMap<_, Vec<Price>> = HashMap::new();
    for model in table.models {
        let from_ms = utc(model.from)?;
        let before_ms = model.before.map_or(Some(i64::MAX), utc)?;
        if from_ms >= before_ms || model.names.is_empty() {
            return None;
        }

        let normal = model.normal.rates()?;
        let long = match model.long {
            Some(category) => Some((table.long_above_input, category.rates()?)),
            None => None,
        };
        for name in model.names {
            if name.is_empty() || name.trim() != name {
                return None;
            }

            let entries = prices.entry(keys.model(name)).or_default();
            if entries
                .iter()
                .any(|p| from_ms < p.before_ms && p.from_ms < before_ms)
            {
                return None;
            }

            entries.push(Price {
                from_ms,
                before_ms,
                normal,
                long,
            });
        }
    }

    Some(Catalog {
        date: table.date,
        prices,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::usage::{Counters, Fact};

    #[test]
    fn exact_aliases_and_effective_intervals() {
        let keys = Keys::new([7; 32], &[8; 24], b"example");
        let prices = load(&keys).unwrap();
        let fact = |model: &str, at: &str| Fact {
            response: [1; 32],
            model: keys.model(model),
            at_ms: utc(at).unwrap(),
            counts: Counters {
                input: 1,
                total: 1,
                ..Counters::default()
            },
        };
        let estimate = |model| prices.estimate(&fact(model, "2026-12-11T00:00:00Z"));

        assert_eq!(estimate("gpt-6.3-astra"), Some(8_000_000));
        assert_eq!(estimate("gpt-5.6"), estimate("gpt-5.6-sol"));
        assert_eq!(estimate("gpt-5.6"), Some(5_000_000));
        assert_eq!(estimate("gpt-6.3-astra-2026-12-11"), None);
        assert_eq!(estimate("codex-auto-review"), None);
        assert_eq!(estimate("gpt-5.4-2026-03-05"), estimate("gpt-5.4"));
        assert_eq!(estimate("gpt-5.4"), Some(2_500_000));
        assert_eq!(estimate("gpt-5.4-unknown"), None);

        let early = fact("gpt-6.3-astra", "2026-12-10T23:59:59Z");
        let promo = fact("gpt-5.6", "2026-12-01T23:59:59Z");
        let mut unpriced_write = fact("gpt-5.4", "2026-12-11T00:00:00Z");
        unpriced_write.counts.writes = 1;

        assert_eq!(prices.estimate(&early), None);
        assert_eq!(prices.estimate(&promo), None);
        assert_eq!(prices.estimate(&unpriced_write), None);
    }

    #[test]
    fn initial_standard_prices_survive_later_catalog_updates() {
        let keys = Keys::new([7; 32], &[8; 24], b"example");
        let catalog = load(&keys).unwrap();
        let as_of = utc("2026-12-27T12:00:00Z").unwrap();
        let amounts = |rates: Rates| (rates.input, rates.read, rates.write, rates.output);

        // Historical expectations from the initial table. The developer check compares
        // open intervals against the latest Standard prices separately.
        let check = |slug: &str, input, read, write: Option<u64>, output, long: bool| {
            let entries = &catalog.prices[&keys.model(slug)];
            let row = entries
                .iter()
                .find(|p| (p.from_ms..p.before_ms).contains(&as_of))
                .unwrap();
            let extended = (
                input * 2,
                Some(read * 2),
                write.map(|w| w * 2),
                output * 3 / 2,
            );

            assert_eq!(
                amounts(row.normal),
                (input, Some(read), write, output),
                "{slug}"
            );
            assert_eq!(
                row.long.map(|(limit, rates)| (limit, amounts(rates))),
                long.then_some((272_000, extended)),
                "{slug}"
            );
        };

        // The published 30-minute write rate is 1.25 times the ordinary input rate.
        let cached = |slug: &str, input, read, output| {
            check(slug, input, read, Some(input * 5 / 4), output, true)
        };

        cached("gpt-6.3-astra", 8_000_000, 400_000, 40_000_000);
        cached("gpt-6.2-sol", 2_000_000, 100_000, 10_000_000);
        cached("gpt-6.2-astra", 8_000_000, 400_000, 40_000_000);
        cached("gpt-6-astra", 10_000_000, 1_000_000, 50_000_000);
        cached("gpt-6.1-sol", 2_000_000, 100_000, 10_000_000);
        cached("gpt-6.1-terra", 1_000_000, 50_000, 5_000_000);
        cached("gpt-6-sol", 2_000_000, 200_000, 10_000_000);
        cached("gpt-6-luna", 100_000, 10_000, 500_000);
        cached("gpt-5.6-sol", 5_000_000, 500_000, 30_000_000);
        cached("gpt-5.6-terra", 2_000_000, 200_000, 12_000_000);
        cached("gpt-5.6-luna", 200_000, 20_000, 1_200_000);
        check("gpt-5.5", 5_000_000, 500_000, None, 30_000_000, true);
        check("gpt-5.4", 2_500_000, 250_000, None, 15_000_000, true);
        check("gpt-5.4-mini", 750_000, 75_000, None, 4_500_000, false);
        check("gpt-5.4-nano", 200_000, 20_000, None, 1_250_000, false);
        check("gpt-5.3-codex", 1_750_000, 175_000, None, 14_000_000, false);
    }

    #[test]
    fn all_input_including_cache_selects_the_whole_request_bracket() {
        let keys = Keys::new([7; 32], &[8; 24], b"example");
        let prices = load(&keys).unwrap();
        let estimate = |input| {
            prices.estimate(&Fact {
                response: [1; 32],
                model: keys.model("gpt-6-sol"),
                at_ms: utc("2026-12-27T00:00:00Z").unwrap(),
                counts: Counters {
                    input,
                    reads: input - 1,
                    writes: 1,
                    output: 1,
                    reasoning: 1,
                    total: input + 1,
                },
            })
        };

        assert_eq!(
            estimate(272_000),
            Some(271_999 * 200_000 + 2_500_000 + 10_000_000)
        );
        assert_eq!(
            estimate(272_001),
            Some(272_000 * 400_000 + 5_000_000 + 15_000_000)
        );
    }

    #[test]
    fn overlapping_prices_do_not_silently_pick_a_winner() {
        let keys = Keys::new([7; 32], &[8; 24], b"example");
        let source = include_str!("../../resources/pricing/standard.json");
        let mut table: Table<'_> = serde_json::from_str(source).unwrap();
        table.models[0].names = table.models[1].names.clone();

        assert!(validate(&keys, table).is_none());
    }
}
