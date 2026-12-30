//! Where the events go so that none hides another, as the web's calendar (FullCalendar) does.

use std::cmp::Reverse;

/// An event in the column of its day. The later ones lie partly over the earlier ones.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// From the left of the column, and where it ends; of 1.
    pub left: f32,
    pub right: f32,
    /// How many it lies over: they are drawn in this order.
    pub depth: usize,
}

struct Columns {
    /// By event, the ones of the next level that it runs into, the busiest first.
    next: Vec<Vec<usize>>,
    /// Where each starts and how wide it is, once known.
    fitted: Vec<Option<(f32, f32)>>,
    places: Vec<Option<Place>>,
}

impl Columns {
    /// Widens an event as far as what is after it lets it. `before`: how many share its width
    /// at its left. Says where it starts.
    fn fit(&mut self, ix: usize, start: f32, before: f32) -> f32 {
        if let Some((from, _)) = self.fitted[ix] {
            return from;
        }
        let share = before + 1.;
        let mut end = None;
        for other in self.next[ix].clone() {
            match end {
                None => end = Some(self.fit(other, start, share)),
                Some(end) => _ = self.fit(other, end, 0.),
            }
        }
        let end = end.unwrap_or(1.);
        let width = (end - start) / share;
        self.fitted[ix] = Some((end - width, width));
        end - width
    }

    fn put(&mut self, ix: usize, left: f32, depth: usize) {
        if self.places[ix].is_some() {
            return;
        }
        let width = self.fitted[ix].map_or(1., |(_, width)| width);
        self.places[ix] = Some(Place {
            left,
            // Twice its width: the next one covers the rest.
            right: (left + width * 2.).min(1.),
            depth,
        });
        for other in self.next[ix].clone() {
            self.put(other, left + width, depth + 1);
        }
    }
}

/// Side by side, those of a day that happen at once. `spans`: where each starts and ends, in
/// any unit, in the order that matters.
pub fn columns(spans: &[(i32, i32)]) -> Vec<Place> {
    let meet = |a: usize, b: usize| spans[a].0 < spans[b].1 && spans[b].0 < spans[a].1;
    // Each in the first level where it runs into nobody.
    let mut levels: Vec<Vec<usize>> = Vec::new();
    for ix in 0..spans.len() {
        let free = levels
            .iter_mut()
            .find(|level| level.iter().all(|other| !meet(ix, *other)));
        match free {
            Some(level) => level.push(ix),
            None => levels.push(vec![ix]),
        }
    }
    for level in &mut levels {
        level.sort_by_key(|ix| spans[*ix].0);
    }
    let mut next = vec![Vec::new(); spans.len()];
    // How many levels lean on each.
    let mut weight = vec![1_usize; spans.len()];
    for depth in (0..levels.len()).rev() {
        for &ix in &levels[depth] {
            let run_into = |level: &Vec<usize>| -> Vec<usize> {
                let all = level.iter().copied();
                all.filter(|other| meet(ix, *other)).collect()
            };
            let mut after = levels[depth + 1..].iter().map(run_into);
            let mut found = after.find(|it| !it.is_empty()).unwrap_or_default();
            found.sort_by_key(|other| Reverse(weight[*other]));
            weight[ix] = 1 + found.first().map_or(0, |other| weight[*other]);
            next[ix] = found;
        }
    }
    let mut first = levels.into_iter().next().unwrap_or_default();
    first.sort_by_key(|ix| Reverse(weight[*ix]));
    let mut columns = Columns {
        next,
        fitted: vec![None; spans.len()],
        places: vec![None; spans.len()],
    };
    for ix in &first {
        columns.fit(*ix, 0., 0.);
    }
    for ix in first {
        columns.put(ix, 0., 0);
    }
    let alone = Place {
        left: 0.,
        right: 1.,
        depth: 0,
    };
    let places = columns.places.into_iter();
    places.map(|place| place.unwrap_or(alone)).collect()
}

/// A piece of an event in the row of a week.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bar {
    /// Which event.
    pub ix: usize,
    /// Its days, from 0; `to` isn't one of them.
    pub from: usize,
    pub to: usize,
    pub lane: usize,
}

/// One under another, those of a row of `days`; at most `most` a day. `spans`: the days of
/// each, the last one not included. Also says how many have no place each day.
pub fn lanes(spans: &[(usize, usize)], days: usize, most: usize) -> (Vec<Bar>, Vec<usize>) {
    let mut taken = vec![vec![false; days]; most];
    let mut hidden = vec![0; days];
    let mut bars = Vec::new();
    for (ix, &(start, end)) in spans.iter().enumerate() {
        let end = end.min(days);
        let mut from = start;
        while from < end {
            // As much of it in one piece as there is room for.
            let fits = (from + 1..=end).rev().find_map(|to| {
                let free = |lane: &Vec<bool>| lane[from..to].iter().all(|taken| !taken);
                Some((taken.iter().position(free)?, to))
            });
            match fits {
                Some((lane, to)) => {
                    taken[lane][from..to].fill(true);
                    bars.push(Bar { ix, from, to, lane });
                    from = to;
                }
                None => {
                    hidden[from] += 1;
                    from += 1;
                }
            }
        }
    }
    (bars, hidden)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(spans: &[(i32, i32)]) -> Vec<(i32, i32)> {
        let percent = |part: f32| (part * 100.).round() as i32;
        let places = columns(spans).into_iter();
        places
            .map(|it| (percent(it.left), percent(it.right)))
            .collect()
    }

    #[test]
    fn those_at_once_share_the_column() {
        assert_eq!(shown(&[(0, 60)]), [(0, 100)]);
        // One after another.
        assert_eq!(shown(&[(0, 60), (60, 90)]), [(0, 100), (0, 100)]);
        // Two at once: the second lies over the right half of the first.
        assert_eq!(shown(&[(0, 60), (30, 90)]), [(0, 100), (50, 100)]);
        assert_eq!(
            shown(&[(0, 60), (0, 60), (0, 60)]),
            [(0, 67), (33, 100), (67, 100)]
        );
        // The third only runs into the long one, and has the place the second left.
        assert_eq!(
            shown(&[(0, 180), (0, 60), (90, 120)]),
            [(0, 100), (50, 100), (50, 100)]
        );
        assert!(columns(&[]).is_empty());
    }

    #[test]
    fn a_week_has_three_a_day_at_most() {
        // Monday to Wednesday, Tuesday, and Thursday in the first lane again.
        let (bars, hidden) = lanes(&[(0, 3), (1, 2), (3, 4)], 7, 3);
        let lanes_of: Vec<_> = bars.iter().map(|bar| (bar.ix, bar.lane)).collect();
        assert_eq!(lanes_of, [(0, 0), (1, 1), (2, 0)]);
        assert_eq!(hidden, [0; 7]);

        // The fourth of a Tuesday has no place there, but it does the day after.
        let (bars, hidden) = lanes(&[(1, 2), (1, 2), (1, 2), (1, 3)], 7, 3);
        assert_eq!(hidden, [0, 1, 0, 0, 0, 0, 0]);
        let last = bars.last().unwrap();
        assert_eq!((last.ix, last.from, last.to), (3, 2, 3));
    }
}
