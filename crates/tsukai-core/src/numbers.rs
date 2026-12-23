//! Whether an episode number can be right.
//!
//! Groups slip: the first episode of a third season goes out as `S03E49`,
//! counted on from the two before, and is corrected a day later. Taken as it
//! stands, it would leave a hole of 36 episodes in the library.

use std::collections::BTreeSet;

use crate::pack::Season;
use crate::release::Item;

/// What is known about the numbers of one season.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Numbers {
    /// Episodes in the seasons before this one. 0 when that is not known.
    pub before: u32,
    /// How many this season has, when somebody knows.
    pub count: Option<u32>,
    /// The ones in the library.
    pub own: BTreeSet<u32>,
    /// The ones the same group has out.
    pub out: BTreeSet<u32>,
}

impl Numbers {
    /// What a library says about a season, going by the seasons before it.
    pub fn of<'a>(season: u32, items: impl IntoIterator<Item = &'a Item>) -> Self {
        let mut earlier = vec![0u32; season.saturating_sub(1).min(100) as usize];
        let mut own = BTreeSet::new();
        for item in items {
            let Item::Episode {
                season: its,
                number,
            } = item
            else {
                continue;
            };
            if *its == season {
                own.insert(*number);
            } else if let Some(count) = its
                .checked_sub(1)
                .and_then(|at| earlier.get_mut(at as usize))
                && *number > 0
            {
                *count += 1;
            }
        }
        let whole = earlier.iter().all(|count| *count > 0);
        Self {
            before: if whole { earlier.iter().sum() } else { 0 },
            own,
            ..Self::default()
        }
    }

    /// Take over what a metadata provider knows, which is more reliable.
    pub fn learn(&mut self, season: u32, seasons: &[Season]) {
        let sum = |wanted: &dyn Fn(u32) -> bool| -> Option<u32> {
            let mut parts = seasons.iter().filter(|part| wanted(part.number)).peekable();
            parts.peek()?;
            parts.map(|part| part.count).sum()
        };
        self.count = sum(&|number| number == season);
        if let Some(before) = sum(&|number| number < season) {
            self.before = before;
        }
    }

    /// Where the unbroken run that ends in `number` begins.
    fn start(&self, number: u32) -> u32 {
        let mut start = number;
        while start > 1 && (self.own.contains(&(start - 1)) || self.out.contains(&(start - 1))) {
            start -= 1;
        }
        start
    }

    fn follows_on(&self, number: u32) -> bool {
        number <= 1 || self.own.contains(&(number - 1)) || self.start(number) <= 1
    }

    /// Whether more should be known before `number` is trusted.
    pub fn doubts(&self, number: u32) -> bool {
        !self.follows_on(number)
    }

    /// The number within the season, or `None` when it cannot be one.
    pub fn settle(&self, number: u32) -> Option<u32> {
        if self.follows_on(number) {
            return Some(number);
        }
        let start = self.start(number);
        let within = number.checked_sub(self.before).filter(|_| self.before > 0);
        match self.count {
            Some(count) if start <= count => Some(number),
            Some(count) => within.filter(|within| (1..=count).contains(within)),
            None => {
                // Only when it is the very next one, counted straight through.
                let last = (1..).take_while(|n| self.own.contains(n)).last();
                let next = [self.before + 1, self.before + last.unwrap_or(0) + 1];
                match within {
                    Some(within) if next.contains(&start) => Some(within),
                    _ => Some(number),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library(seasons: &[(u32, u32)]) -> Vec<Item> {
        seasons
            .iter()
            .flat_map(|(season, count)| {
                (1..=*count).map(|number| Item::Episode {
                    season: *season,
                    number,
                })
            })
            .collect()
    }

    fn known(counts: &[(u32, Option<u32>)]) -> Vec<Season> {
        counts
            .iter()
            .map(|(number, count)| Season {
                number: *number,
                count: *count,
                ..Season::default()
            })
            .collect()
    }

    #[test]
    fn a_number_counted_straight_through_is_put_right() {
        // From the library alone, and from the counts alone.
        let own = Numbers::of(3, &library(&[(1, 24), (2, 24)]));
        assert_eq!(own.settle(49), Some(1));
        let mut told = Numbers::default();
        told.learn(3, &known(&[(1, Some(24)), (2, Some(24)), (3, Some(12))]));
        assert_eq!((told.settle(49), told.settle(60)), (Some(1), Some(12)));
        assert_eq!((told.settle(61), told.settle(30)), (None, None));
        // The rest of the season is there already, as when following late.
        let mut late = Numbers::of(3, &library(&[(1, 24), (2, 24), (3, 12)]));
        assert_eq!(late.settle(49), Some(1));
        late.learn(3, &known(&[(1, Some(24)), (2, Some(24)), (3, Some(12))]));
        assert_eq!(late.settle(49), Some(1));
        assert!(late.doubts(49));
    }

    #[test]
    fn a_number_that_follows_on_is_never_doubted() {
        // A season may get longer than anybody has written down.
        let mut numbers = Numbers::of(3, &library(&[(1, 24), (2, 24), (3, 12)]));
        numbers.learn(3, &known(&[(1, Some(24)), (2, Some(24)), (3, Some(12))]));
        assert_eq!(numbers.settle(13), Some(13));
        // Two halves of a season count as one.
        numbers.learn(3, &known(&[(2, Some(24)), (3, Some(12)), (3, Some(12))]));
        assert_eq!(numbers.settle(20), Some(20));
        // A long second season after a short first one.
        let mut long = Numbers::of(2, &library(&[(1, 12)]));
        long.out = (1..=40).collect();
        assert_eq!(long.settle(13), Some(13));
        assert_eq!(long.settle(30), Some(30));
        // A library that counts straight through within its season folders.
        let through: Vec<Item> = (26..=37)
            .map(|number| Item::Episode { season: 2, number })
            .chain(library(&[(1, 25)]))
            .collect();
        assert_eq!(Numbers::of(2, &through).settle(38), Some(38));
        assert_eq!(Numbers::default().settle(49), Some(49));
        assert_eq!(numbers.settle(0), Some(0));
    }
}
