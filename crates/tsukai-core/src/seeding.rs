//! When a finished torrent's local copy may go.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum SeedPolicy {
    /// Until this much has been given back, or this many days have passed.
    RatioOrTime { ratio: f64, days: u32 },
    /// As soon as the upload to Drive is confirmed.
    None,
    /// For as long as the finished downloads fit in this many bytes together;
    /// the oldest goes first.
    DiskBudget { bytes: u64 },
}

impl Default for SeedPolicy {
    fn default() -> Self {
        Self::RatioOrTime {
            ratio: 1.0,
            days: 7,
        }
    }
}

/// A torrent whose files are all in Drive.
#[derive(Debug, Clone, PartialEq)]
pub struct Seed {
    pub job: i64,
    pub policy: SeedPolicy,
    pub downloaded: u64,
    pub uploaded: u64,
    /// Epoch seconds.
    pub since: i64,
}

/// The jobs whose local copy has done its duty.
pub fn finished(seeds: &[Seed], now: i64) -> Vec<i64> {
    let mut done: Vec<i64> = seeds
        .iter()
        .filter(|seed| match seed.policy {
            SeedPolicy::None => true,
            SeedPolicy::RatioOrTime { ratio, days } => {
                now - seed.since >= i64::from(days) * 86_400
                    || seed.uploaded as f64 >= ratio * seed.downloaded as f64
            }
            SeedPolicy::DiskBudget { .. } => false,
        })
        .map(|seed| seed.job)
        .collect();

    let mut budgeted: Vec<_> = seeds
        .iter()
        .filter_map(|seed| match seed.policy {
            SeedPolicy::DiskBudget { bytes } => Some((seed, bytes)),
            _ => None,
        })
        .collect();
    budgeted.sort_by_key(|(seed, _)| seed.since);
    let mut held: u64 = budgeted.iter().map(|(seed, _)| seed.downloaded).sum();
    for (seed, budget) in budgeted {
        if held > budget {
            done.push(seed.job);
            held -= seed.downloaded;
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(job: i64, policy: SeedPolicy, uploaded: u64, since: i64) -> Seed {
        Seed {
            job,
            policy,
            downloaded: 100,
            uploaded,
            since,
        }
    }

    #[test]
    fn a_ratio_or_a_week_is_enough() {
        let policy = SeedPolicy::default();
        let now = 8 * 86_400;
        let seeds = [
            seed(1, policy, 99, now - 60),
            seed(2, policy, 100, now - 60),
            seed(3, policy, 0, 0),
            seed(4, SeedPolicy::None, 0, now),
        ];
        assert_eq!(finished(&seeds, now), [2, 3, 4]);
    }

    #[test]
    fn a_disk_budget_drops_the_oldest_first() {
        let policy = SeedPolicy::DiskBudget { bytes: 200 };
        let seeds = [
            seed(1, policy, 0, 30),
            seed(2, policy, 0, 10),
            seed(3, policy, 0, 20),
        ];
        assert_eq!(finished(&seeds, 40), [2]);
    }
}
