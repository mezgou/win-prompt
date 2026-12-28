//! Integer Standard API reference prices. The charged categories are disjoint.

use std::collections::HashMap;

use super::usage::{Counters, Digest, Fact};

#[derive(Debug, Clone, Copy)]
pub(crate) struct Rates {
    /// Microdollars per million tokens, including the reference 30-minute write rate.
    pub(crate) input: u64,
    pub(crate) read: Option<u64>,
    pub(crate) write: Option<u64>,
    pub(crate) output: u64,
}

impl Rates {
    /// None means the entire response is unpriced, never an omitted line item.
    fn cost(self, counts: Counters) -> Option<u128> {
        let categories = [
            (counts.ordinary()?, Some(self.input)),
            (counts.reads, self.read),
            (counts.writes, self.write),
            (counts.output, Some(self.output)),
        ];

        categories.into_iter().try_fold(0_u128, |sum, (n, rate)| {
            if n == 0 {
                return Some(sum);
            }

            sum.checked_add(u128::from(n).checked_mul(u128::from(rate?))?)
        })
    }
}

pub(crate) struct Price {
    pub(crate) from_ms: i64,
    pub(crate) before_ms: i64,
    pub(crate) normal: Rates,
    pub(crate) long: Option<(u64, Rates)>,
}

pub(crate) struct Catalog {
    pub(crate) date: &'static str,
    pub(crate) prices: HashMap<Digest, Vec<Price>>,
}

impl Catalog {
    /// Pick one price by exact model key and half-open UTC interval before aggregation.
    pub(crate) fn estimate(&self, fact: &Fact) -> Option<u128> {
        let mut matches = self
            .prices
            .get(&fact.model)?
            .iter()
            .filter(|price| (price.from_ms..price.before_ms).contains(&fact.at_ms));
        let price = matches.next()?;
        if matches.next().is_some() {
            return None;
        }

        let rates = match price.long {
            Some((threshold, rates)) if fact.counts.input > threshold => rates,
            _ => price.normal,
        };

        rates.cost(fact.counts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_and_missing_category() {
        let counts = Counters {
            input: 12_000,
            reads: 4_000,
            writes: 7_000,
            output: 2_600,
            reasoning: 600,
            total: 14_600,
        };
        let rates = Rates {
            input: 2_000_000,
            read: Some(200_000),
            write: Some(2_500_000),
            output: 10_000_000,
        };
        let missing = Rates {
            write: None,
            ..rates
        };

        assert_eq!(rates.cost(counts), Some(46_300_000_000));
        assert_eq!(missing.cost(counts), None);
        assert_eq!(
            missing.cost(Counters {
                writes: 0,
                ..counts
            }),
            Some(42_800_000_000)
        );
    }

    #[test]
    fn extreme_cost_cannot_wrap() {
        let rates = Rates {
            input: u64::MAX,
            read: None,
            write: None,
            output: u64::MAX,
        };
        let counts = Counters {
            input: u64::MAX,
            output: 3,
            ..Counters::default()
        };

        assert_eq!(rates.cost(counts), None);
    }
}
