//! Work done a quarter turn round, for a strategy that only runs along the frame's X: a face's rows
//! along Y are the rows along X of everything turned, turned back again.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_cam_model::{Finding, FixtureAvoid, Move, MoveKind};

use crate::fixtures::Fixtures;
use crate::probe::Obstacle;

/// `p` turned a quarter so the frame's Y lies along X.
pub(crate) fn quarter(p: Vec2) -> Vec2 {
    Vec2::new(p.y, -p.x)
}

/// `at` turned back from [`quarter`].
fn back([x, y, z]: [f64; 3]) -> [f64; 3] {
    [-y, x, z]
}

fn seg(s: &Seg2) -> Seg2 {
    match *s {
        Seg2::Line { a, b } => Seg2::Line { a: quarter(a), b: quarter(b) },
        Seg2::Arc { center, radius, start, sweep } => {
            Seg2::Arc { center: quarter(center), radius, start: start - std::f64::consts::FRAC_PI_2, sweep }
        }
        Seg2::Cubic { p0, p1, p2, p3 } => Seg2::Cubic { p0: quarter(p0), p1: quarter(p1), p2: quarter(p2), p3: quarter(p3) },
        Seg2::Conic { a, apex, b, w } => Seg2::Conic { a: quarter(a), apex: quarter(apex), b: quarter(b), w },
        Seg2::Bezier { n, p } => Seg2::Bezier { n, p: p.map(quarter) },
    }
}

fn region(r: &Region2) -> Region2 {
    let lp = |l: &Loop2| Loop2 { segs: l.segs.iter().map(seg).collect() };
    Region2 { outer: lp(&r.outer), holes: r.holes.iter().map(lp).collect() }
}

/// The rectangle `r` turned.
pub(crate) fn rect(([x0, y0], [x1, y1]): crate::face::Rect) -> crate::face::Rect {
    ([y0, -x1], [y1, -x0])
}

/// `moves` and `findings` made on turned work, turned back.
pub(crate) fn turned_back(moves: &mut [Move], findings: &mut [Finding]) {
    for m in moves {
        m.to = back(m.to);
        if let MoveKind::Arc { center, normal, .. } = &mut m.kind {
            *center = back(*center);
            *normal = back(*normal);
        }
    }
    for f in findings {
        f.at = back(f.at);
    }
}

/// The fixtures, and the other part bodies, turned with the work. Not the picked body itself
/// ([`Fixtures::own_part`]): a face, the only one to turn its work, is never given it.
pub(crate) struct Turned<'a> {
    fixtures: &'a dyn Fixtures,
    parts: Vec<Obstacle>,
    real: Vec<Obstacle>,
    ignored: Option<Box<Turned<'a>>>,
}

impl<'a> Turned<'a> {
    pub(crate) fn new(fixtures: &'a dyn Fixtures) -> Self {
        let turned = |list: &[Obstacle]| list.iter().map(|o| Obstacle { regions: o.regions.iter().map(region).collect(), ..o.clone() }).collect();
        let (parts, real) = (turned(fixtures.parts()), turned(fixtures.real_part()));
        // The ignored ones hold no ignored ones of their own.
        let ignored = fixtures.ignored().map(|f| Box::new(Turned { fixtures: f, parts: Vec::new(), real: Vec::new(), ignored: None }));
        Turned { fixtures, parts, real, ignored }
    }
}

/// Where a point of the turned frame is in the fixtures' own.
fn from(p: Vec2) -> Vec2 {
    Vec2::new(-p.y, p.x)
}

impl Fixtures for Turned<'_> {
    fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<(String, Region2)>, String> {
        Ok(self.fixtures.section(low, high, tol)?.into_iter().map(|(name, r)| (name, region(&r))).collect())
    }
    fn top(&self) -> Option<f64> {
        self.fixtures.top()
    }
    fn top_near(&self, name: &str, at: Vec2, reach: f64) -> Option<f64> {
        self.fixtures.top_near(name, from(at), reach)
    }
    fn unchecked(&self) -> Vec<(String, String)> {
        self.fixtures.unchecked()
    }
    fn names(&self) -> Vec<String> {
        self.fixtures.names()
    }
    fn avoid(&self) -> FixtureAvoid {
        self.fixtures.avoid()
    }
    fn piece(&self, name: &str, at: Vec2, reach: f64, low: f64, high: f64) -> Option<String> {
        self.fixtures.piece(name, from(at), reach, low, high)
    }
    fn ignored(&self) -> Option<&dyn Fixtures> {
        self.ignored.as_deref().map(|f| f as &dyn Fixtures)
    }
    fn parts(&self) -> &[Obstacle] {
        &self.parts
    }
    fn real_part(&self) -> &[Obstacle] {
        &self.real
    }
    fn past_own_part(&self) -> f64 {
        self.fixtures.past_own_part()
    }
    fn part_stock(&self) -> f64 {
        self.fixtures.part_stock()
    }
    fn not_kept(&self, name: &str) -> bool {
        self.fixtures.not_kept(name)
    }
    fn stopped(&self) -> bool {
        self.fixtures.stopped()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quarter_turn_and_back_is_where_it_was() {
        let p = Vec2::new(3.0, -7.0);
        let q = quarter(p);
        assert_eq!(from(q), p);
        assert_eq!(back([q.x, q.y, 2.0]), [3.0, -7.0, 2.0]);
        assert_eq!(rect(([1.0, 2.0], [5.0, 9.0])), ([2.0, -5.0], [9.0, -1.0]));
        // An arc from (5, 2) turned starts at (2, -5): straight down from its middle.
        let arc = Seg2::Arc { center: Vec2::new(1.0, 2.0), radius: 4.0, start: 0.0, sweep: 1.1 };
        let Seg2::Arc { center, radius, start, sweep } = seg(&arc) else { panic!("an arc stays an arc") };
        assert_eq!((center, radius, sweep), (Vec2::new(2.0, -1.0), 4.0, 1.1));
        assert_eq!(start, -std::f64::consts::FRAC_PI_2);
    }
}
