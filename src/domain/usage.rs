//! Sanitized evidence shared by the reader, index and period summaries.

use jiff::civil::Date;

use super::period::{Calendar, Period};
use super::pricing::Catalog;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HistoryError {
    ScopeChanged,
    NewerIndex,
    RebuildRequired,
    DiskFull,
    Unavailable,
}

pub(crate) type Digest = [u8; 32];
pub(crate) const RETENTION_MS: i64 = 35 * 86_400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Counters {
    pub(crate) input: u64,
    pub(crate) reads: u64,
    pub(crate) writes: u64,
    pub(crate) output: u64,
    pub(crate) reasoning: u64,
    pub(crate) total: u64,
}

impl Counters {
    pub(crate) fn ordinary(self) -> Option<u64> {
        self.input.checked_sub(self.reads.checked_add(self.writes)?)
    }

    pub(crate) fn valid(self) -> bool {
        self.ordinary().is_some()
            && self.reasoning <= self.output
            && self.input.checked_add(self.output) == Some(self.total)
            && i64::try_from(self.total).is_ok()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Fact {
    pub(crate) response: Digest,
    pub(crate) at_ms: i64,
    pub(crate) model: Digest,
    pub(crate) counts: Counters,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) enum Gap {
    Missing,
    Unreadable,
    InvalidRecord,
    Oversize,
    Legacy,
    Unmatched,
    Archive,
    PendingLine,
    Attribution,
    Conflict,
    Overflow,
}

/// A dated gap affects only its own local periods. An absent instant affects all.
#[derive(Clone, Copy)]
pub(crate) struct Issue {
    pub(crate) reason: Gap,
    pub(crate) at_ms: Option<i64>,
    pub(crate) reference: Option<Digest>,
}

impl Issue {
    pub(crate) fn new(reason: Gap, at_ms: Option<i64>) -> Self {
        Self {
            reason,
            at_ms,
            reference: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub(crate) modified: u64,
    pub(crate) length: u64,
    pub(crate) compressed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScanState {
    Reading,
    Complete,
    PendingLine,
    /// An archive read failed before the decoder could finish.
    Unreadable,
    Damaged,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Checkpoint {
    pub(crate) generation: u64,
    pub(crate) stamp: Stamp,
    /// Complete decompressed lines only. Never used to seek within a compressed file.
    pub(crate) offset: u64,
    pub(crate) boundary: Digest,
    pub(crate) state: ScanState,
}

#[derive(Default)]
pub(crate) struct Batch {
    pub(crate) facts: Vec<Fact>,
    pub(crate) issues: Vec<Issue>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UsageSnapshot {
    pub(crate) period: Period,
    pub(crate) start: Date,
    pub(crate) end: Date,
    pub(crate) cutoff_ms: i64,
    pub(crate) totals: Option<Totals>,
    pub(crate) gaps: Vec<Gap>,
    pub(crate) indexing: bool,
    pub(crate) catalog_date: &'static str,
}

impl UsageSnapshot {
    pub(crate) fn partial_history(&self) -> bool {
        self.indexing || !self.gaps.is_empty()
    }

    pub(crate) fn partial_pricing(&self) -> bool {
        self.totals
            .is_some_and(|t| t.priced_tokens != 0 && t.priced_tokens < t.tokens)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Totals {
    pub(crate) ordinary_input: u64,
    pub(crate) cache_reads: u64,
    pub(crate) cache_writes: u64,
    pub(crate) output: u64,
    /// Included in output, not a fifth category.
    pub(crate) reasoning: u64,
    pub(crate) tokens: u64,
    pub(crate) priced_tokens: u64,
    pub(crate) trillionths: Option<u128>,
}

impl Totals {
    /// Update the pair atomically so an overflow cannot leave a mixed subtotal.
    fn include(self, counts: Counters, cost: Option<u128>) -> Option<Self> {
        let (priced_tokens, trillionths) = match cost {
            Some(amount) => (
                self.priced_tokens.checked_add(counts.total)?,
                Some(self.trillionths.unwrap_or_default().checked_add(amount)?),
            ),
            None => (self.priced_tokens, self.trillionths),
        };

        Some(Self {
            ordinary_input: self.ordinary_input.checked_add(counts.ordinary()?)?,
            cache_reads: self.cache_reads.checked_add(counts.reads)?,
            cache_writes: self.cache_writes.checked_add(counts.writes)?,
            output: self.output.checked_add(counts.output)?,
            reasoning: self.reasoning.checked_add(counts.reasoning)?,
            tokens: self.tokens.checked_add(counts.total)?,
            priced_tokens,
            trillionths,
        })
    }
}

/// Aggregates only committed facts. A duplicate correction restarts the bounded query.
#[derive(Default, Clone)]
pub(crate) struct Summaries {
    totals: [Totals; 3],
    seen: [bool; 3],
    gaps: [Vec<Gap>; 3],
}

impl Summaries {
    pub(crate) fn include(&mut self, cal: &Calendar, prices: &Catalog, fact: &Fact) {
        let selected = cal.membership(fact.at_ms);
        let price = prices.estimate(fact);

        for (i, active) in selected.into_iter().enumerate() {
            if active {
                self.seen[i] = true;
                if let Some(total) = self.totals[i].include(fact.counts, price) {
                    self.totals[i] = total;
                } else {
                    self.flag(i, Gap::Overflow);
                }
            }
        }
    }

    pub(crate) fn gap(&mut self, cal: &Calendar, gap: Gap, at_ms: Option<i64>) {
        let selected = at_ms.map_or([true; 3], |at| cal.membership(at));

        for (i, active) in selected.into_iter().enumerate() {
            if active {
                self.flag(i, gap);
            }
        }
    }

    fn flag(&mut self, i: usize, gap: Gap) {
        if !self.gaps[i].contains(&gap) {
            self.gaps[i].push(gap);
        }
    }

    pub(crate) fn clear_source_gaps(&mut self) {
        for reasons in &mut self.gaps {
            reasons.retain(|reason| {
                matches!(reason, Gap::Attribution | Gap::Conflict | Gap::Overflow)
            });
        }
    }

    pub(crate) fn snapshot(
        &self,
        cal: &Calendar,
        prices: &Catalog,
        indexing: bool,
    ) -> [UsageSnapshot; 3] {
        Period::ALL.map(|period| {
            let i = period.index();
            let gaps = self.gaps[i].clone();
            let unknown = !self.seen[i] && (indexing || !gaps.is_empty());
            let mut totals = self.totals[i];
            if totals.tokens == 0 {
                totals.trillionths = Some(0);
            } else if totals.priced_tokens == 0 {
                totals.trillionths = None;
            }

            UsageSnapshot {
                period,
                start: cal.start[i],
                end: cal.end,
                cutoff_ms: cal.cutoff_ms,
                totals: (!unknown && !gaps.contains(&Gap::Overflow)).then_some(totals),
                gaps,
                indexing,
                catalog_date: prices.date,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use jiff::tz::TimeZone;

    use super::*;
    use crate::domain::pricing::{Price, Rates};

    fn setup() -> (Summaries, Calendar, Catalog, Fact) {
        let cal = Calendar::new("2026-12-27T02:00:00Z".parse().unwrap(), TimeZone::UTC);
        let price = Price {
            from_ms: 0,
            before_ms: i64::MAX,
            normal: Rates {
                input: 2_000_000,
                read: Some(200_000),
                write: Some(2_500_000),
                output: 10_000_000,
            },
            long: None,
        };
        let prices = Catalog {
            date: "fixture",
            prices: HashMap::from([([1; 32], vec![price])]),
        };
        let fact = Fact {
            response: [2; 32],
            at_ms: cal.cutoff_ms - 1,
            model: [1; 32],
            counts: Counters {
                input: 12_000,
                reads: 4_000,
                writes: 7_000,
                output: 2_600,
                reasoning: 600,
                total: 14_600,
            },
        };

        (Summaries::default(), cal, prices, fact)
    }

    #[test]
    fn coverage_distinguishes_empty_unknown_and_unpriced() {
        let (mut summaries, cal, prices, mut fact) = setup();

        assert!(summaries.snapshot(&cal, &prices, true)[0].totals.is_none());
        let empty = summaries.snapshot(&cal, &prices, false)[0].totals.unwrap();
        assert_eq!((empty.tokens, empty.trillionths), (0, Some(0)));

        summaries.gap(&cal, Gap::Missing, None);
        assert!(summaries.snapshot(&cal, &prices, false)[0].totals.is_none());

        fact.model = [0; 32];
        summaries.include(&cal, &prices, &fact);
        let sample = &summaries.snapshot(&cal, &prices, false)[0];
        let unpriced = sample.totals.unwrap();
        assert!(sample.partial_history());
        assert_eq!((unpriced.tokens, unpriced.trillionths), (14_600, None));
    }

    #[test]
    fn each_response_is_priced_separately_and_reasoning_is_a_subset() {
        let (mut summaries, cal, prices, mut fact) = setup();
        summaries.include(&cal, &prices, &fact);
        fact.response = [3; 32];
        summaries.include(&cal, &prices, &fact);

        let total = summaries.snapshot(&cal, &prices, false)[0].totals.unwrap();

        assert_eq!(total.tokens, 29_200);
        assert_eq!(total.priced_tokens, total.tokens);
        assert_eq!(total.trillionths, Some(92_600_000_000));
        assert_eq!(total.ordinary_input, 2_000);
        assert_eq!(total.reasoning, 1_200);
        assert_eq!(total.output, 5_200);

        fact.model = [9; 32];
        summaries.include(&cal, &prices, &fact);
        let sample = &summaries.snapshot(&cal, &prices, false)[0];

        assert!(sample.partial_pricing());
        assert_eq!(sample.totals.unwrap().tokens, 43_800);
        assert_eq!(sample.totals.unwrap().trillionths, Some(92_600_000_000));
    }

    #[test]
    fn overflow_clears_the_entire_affected_pair() {
        let (mut summaries, cal, prices, fact) = setup();
        summaries.totals[0].trillionths = Some(u128::MAX);

        summaries.include(&cal, &prices, &fact);
        let result = summaries.snapshot(&cal, &prices, false);

        assert!(result[0].totals.is_none());
        assert_eq!(result[0].gaps, [Gap::Overflow]);
        assert_eq!(result[1].totals.unwrap().tokens, 14_600);
    }
}
