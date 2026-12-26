//! A part's loose corners and edges, found by place. A file can state them by the ten thousand,
//! and every point of a check asks which of them it is at.

use crate::facets::Loose;
use solidcraft_math::{Vec3, Vec3Geom};

/// The most lines in a node that is split no further.
const LEAF: usize = 8;

/// One box of the tree: its lines are `count` from `first`, or it is split in the nodes `first` and `first` + 1.
#[derive(Clone, Copy, Debug)]
struct Node {
    lo: Vec3,
    hi: Vec3,
    first: usize,
    count: usize,
}

/// Loose corners and edges in a tree of boxes, each box as wide as any of [`Loose`]'s questions reach.
#[derive(Debug, Default)]
pub(crate) struct LooseLines {
    lines: Vec<Loose>,
    nodes: Vec<Node>,
}

impl From<Vec<Loose>> for LooseLines {
    fn from(lines: Vec<Loose>) -> LooseLines {
        let mut boxed: Vec<([Vec3; 2], Loose)> = lines.into_iter().map(|l| (l.about(), l)).collect();
        let empty = Node { lo: Vec3::ZERO, hi: Vec3::ZERO, first: 0, count: 0 };
        let mut nodes = vec![empty];
        let mut todo = vec![(0, 0, boxed.len())];
        while let Some((node, start, end)) = todo.pop() {
            let Some(part) = boxed.get_mut(start..end) else { continue };
            let none = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
            let (lo, hi) = part.iter().fold((none, -none), |(lo, hi), (b, _)| (lo.min(b[0]), hi.max(b[1])));
            let mut told = Node { lo, hi, first: start, count: part.len() };
            if part.len() > LEAF {
                // Split where the lines themselves are spread the widest, half to each side.
                let middle = |l: &Loose| l.middle();
                let (a, b) = part.iter().fold((none, -none), |(a, b), (_, l)| (a.min(middle(l)), b.max(middle(l))));
                let span = b - a;
                let along = move |l: &Loose| {
                    let m = l.middle();
                    if span.x >= span.y && span.x >= span.z {
                        m.x
                    } else if span.y >= span.z {
                        m.y
                    } else {
                        m.z
                    }
                };
                let half = part.len() / 2;
                part.select_nth_unstable_by(half, |a, b| along(&a.1).total_cmp(&along(&b.1)));
                told = Node { first: nodes.len(), count: 0, ..told };
                todo.extend([(nodes.len(), start, start + half), (nodes.len() + 1, start + half, end)]);
                nodes.extend([empty, empty]);
            }
            if let Some(n) = nodes.get_mut(node) {
                *n = told;
            }
        }
        LooseLines { lines: boxed.into_iter().map(|(_, l)| l).collect(), nodes }
    }
}

#[cfg(test)]
impl FromIterator<Loose> for LooseLines {
    fn from_iter<T: IntoIterator<Item = Loose>>(lines: T) -> LooseLines {
        lines.into_iter().collect::<Vec<_>>().into()
    }
}

impl LooseLines {
    /// Those whose box holds `p`, until `said` says it has heard enough.
    fn each(&self, p: Vec3, said: &mut dyn FnMut(&Loose) -> bool) {
        let mut path = if self.lines.is_empty() { Vec::new() } else { vec![0] };
        while let Some(node) = path.pop().and_then(|n: usize| self.nodes.get(n)) {
            let (lo, hi) = (node.lo, node.hi);
            if p.x < lo.x || p.y < lo.y || p.z < lo.z || p.x > hi.x || p.y > hi.y || p.z > hi.z {
                continue;
            }
            if node.count == 0 {
                path.extend([node.first, node.first + 1]);
            } else if self.lines.get(node.first..node.first + node.count).unwrap_or(&[]).iter().any(&mut *said) {
                return;
            }
        }
    }

    /// Whether `p` is within the tolerance of any of them, where the kernel says a point is on the part.
    pub(crate) fn hold(&self, p: Vec3) -> bool {
        let mut held = false;
        self.each(p, &mut |l| {
            held = l.holds(p);
            held
        });
        held
    }

    /// The most any of them is loose by at `foot` ([`Loose::at`]), 0 where it is on none. `share` is
    /// at most [`Loose::FURTHEST`].
    pub(crate) fn most_at(&self, foot: Vec3, share: f64) -> f64 {
        let mut most = 0.0_f64;
        self.each(foot, &mut |l| {
            most = most.max(l.at(foot, share).unwrap_or(0.0));
            false
        });
        most
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_finds_the_loose_lines_that_asking_every_one_finds() {
        let mut seed = 7_u64;
        let mut next = |lo: f64, hi: f64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            lo + (hi - lo) * ((seed >> 33) as f64 / (1_u64 << 31) as f64)
        };
        for n in [0, 1, 8, 9, 700] {
            // Corners, short pieces and edges right across, stated from a hair to a tenth of the part.
            let lines: Vec<Loose> = (0..n)
                .map(|k| {
                    let a = Vec3::new(next(0.0, 50.0), next(0.0, 50.0), next(0.0, 50.0));
                    let long = [0.0, 1.0, 40.0][k % 3];
                    let b = a + Vec3::new(next(-long, long), next(-long, long), next(-long, long));
                    Loose::between([a, b], [next(0.02, 0.9), next(0.02, if k % 50 == 0 { 5.0 } else { 0.9 })])
                })
                .collect();
            let tree = LooseLines::from(lines.clone());
            let mut on = 0;
            for k in 0..4000 {
                let mut p = Vec3::new(next(-2.0, 52.0), next(-2.0, 52.0), next(-2.0, 52.0));
                if let Some(l) = lines.get(k % lines.len().max(1)).filter(|_| k % 2 == 0) {
                    p = l.middle() + (p - Vec3::new(25.0, 25.0, 25.0)) * 0.04;
                }
                assert_eq!(tree.hold(p), lines.iter().any(|l| l.holds(p)));
                on += usize::from(tree.hold(p));
                for share in [0.0, 1.0, Loose::FURTHEST] {
                    assert_eq!(tree.most_at(p, share), lines.iter().filter_map(|l| l.at(p, share)).fold(0.0, f64::max));
                }
            }
            assert!(n < 8 || on > 50, "{n}: {on}");
        }
    }
}
