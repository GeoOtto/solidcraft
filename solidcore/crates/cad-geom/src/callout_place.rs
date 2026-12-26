//! Where a dimension read off a print goes on the thing it measures: beside a circle with a leader,
//! round a bolt circle, or between two things with an extension line from each; and which of
//! several equal sizes a callout stands at. Plain points in, lines and points out; the application
//! says what is measured, and draws.
//!
//! A callout lies on a [`Sheet`]: the way its view of the print reads. Across the sheet it stays
//! where the draftsman put it, and only its depth is that of the thing it is for.

use std::f64::consts::TAU;

use cad_values::Vec3;

use crate::vec_geom::Vec3Geom as _;

/// How near a measured place or size must be to count as the same, mm.
pub const SAME_MM: f64 = 1e-3;
/// How far off its face a point to be seen by is, mm.
const OFF_MM: f64 = 0.05;
/// How much worse than standing off to the side of what it measures a callout standing past its
/// ends is: a dimension's number is between its extension lines unless there is no room.
const PAST_ENDS: f64 = 10.0;
/// How near a leader's end is to the round it points at, as a share of the letters' height.
const AT_RIM: f64 = 0.5;
/// How near its words a leader's end is the one at them, as a share of the letters' height.
const AT_WORDS: f64 = 1.5;
/// How far off its words a callout's own dimension line can pass, in letters.
const BY_WORDS: f64 = 1.0;
/// A direction's part smaller than this is none.
const NO_PART: f64 = 1e-6;
/// How far short of what it measures a dimension's drawn line may stop (its arrow's head is drawn
/// apart from it), as a share of the letters' height.
const ARROW: f64 = 1.25;
/// How far from the place it stands at an ordinate's line may be drawn, as a share of the letters'
/// height.
const AT_LINE: f64 = 0.3;
/// How nearly along its size a dimension's drawn line runs, as the cosine: about 1 degree.
const DRAWN_ALONG: f64 = 0.9998;
/// How square a drawn line runs to a direction: about 1 degree, as the cosine.
const SQUARE: f64 = 0.02;
/// Most points given for one thing to be seen by.
const MAX_SEEN: usize = 24;
/// Points round a rim it is seen by, and a bolt circle is drawn with.
const RIM_POINTS: usize = 8;
const RING_POINTS: usize = 64;
/// How nearly along a direction counts as along it: about 0.1 degree, as the cosine.
const ALONG: f64 = 0.999_998;

/// A circle: its middle, the way through it and its radius.
#[derive(Clone, Copy, Debug)]
pub struct Rim {
    /// Its middle.
    pub center: Vec3,
    /// The way through it.
    pub axis: Vec3,
    /// Its radius.
    pub radius: f64,
}

/// A callout's box over the part: how its view reads, and where and how big it is there.
#[derive(Clone, Copy, Debug)]
pub struct Sheet {
    /// The way its words read.
    pub right: Vec3,
    /// The way up its words.
    pub up: Vec3,
    /// The middle of the box.
    pub middle: Vec3,
    /// Its size the way its words read.
    pub wide: f64,
    /// Its size up its words.
    pub high: f64,
}

/// A callout as it goes on what it is for: its sheet at that depth, its lines, each arrow's tip and
/// where it comes from, and for each thing it is for the points it is seen by, just off it.
#[derive(Clone, Debug)]
pub struct Place {
    /// Its box, at the depth of what it is for.
    pub sheet: Sheet,
    /// Its lines, each point to point.
    pub lines: Vec<Vec<Vec3>>,
    /// Each arrow's tip and where it comes from.
    pub arrows: Vec<[Vec3; 2]>,
    /// For each thing it is for, the points it is seen by.
    pub seen: Vec<Vec<Vec3>>,
}

/// One of the two things a distance is between: where it may be measured from, and its points to be
/// seen by.
#[derive(Clone, Debug)]
pub struct End {
    /// Where it may be measured from.
    pub from: Vec<Vec3>,
    /// The points it is seen by.
    pub seen: Vec<Vec3>,
}

/// Two things a size could be between, and the way from one to the other.
#[derive(Clone, Debug)]
pub struct Span {
    /// The way from one to the other.
    pub along: Vec3,
    /// The one it starts at.
    pub a: End,
    /// The one it ends at.
    pub b: End,
}

impl Sheet {
    /// From its corners as read: lower left, lower right, upper right, upper left.
    pub fn of([bl, br, tr, tl]: [Vec3; 4]) -> Option<Self> {
        let (right, up) = ((br - bl).normalized()?, (tl - bl).normalized()?);
        Some(Self {
            right,
            up,
            middle: bl.lerp(tr, 0.5),
            wide: br.dist(bl),
            high: tl.dist(bl),
        })
    }

    /// The top, front and side views, for looking at what each could show and not where.
    pub fn standard() -> [Self; 3] {
        [(Vec3::X, Vec3::Y), (Vec3::X, Vec3::Z), (Vec3::Y, Vec3::Z)].map(|(right, up)| Self {
            right,
            up,
            middle: Vec3::ZERO,
            wide: 1.0,
            high: 1.0,
        })
    }

    /// Toward whoever reads it.
    pub fn toward(&self) -> Vec3 {
        self.right.cross(self.up)
    }

    /// `at` as seen on the sheet: across and up from its middle, in the height of its letters.
    pub fn seen(&self, at: Vec3) -> [f64; 2] {
        let letter = self.wide.min(self.high).max(SAME_MM);
        [self.right, self.up].map(|way| (at - self.middle).dot(way) / letter)
    }

    /// Half the box along `d`.
    fn half(&self, d: Vec3) -> f64 {
        (self.right.dot(d).abs() * self.wide + self.up.dot(d).abs() * self.high) * 0.5
    }

    /// The same place looked at from the other side.
    #[must_use]
    pub fn from_behind(self) -> Self {
        Self {
            right: -self.right,
            ..self
        }
    }

    /// Its corners: lower left, lower right, upper right, upper left.
    pub fn corners(&self) -> [Vec3; 4] {
        let (r, u) = (self.right * (self.wide * 0.5), self.up * (self.high * 0.5));
        let m = self.middle;
        [m - r - u, m + r - u, m + r + u, m - r + u]
    }

    /// Its corners as text in it reads, bottom left, bottom right, top right, top left; `upright`
    /// text runs up the sheet.
    pub fn read(&self, upright: bool) -> [Vec3; 4] {
        let [bl, br, tr, tl] = self.corners();
        if upright {
            [br, tr, tl, bl]
        } else {
            [bl, br, tr, tl]
        }
    }

    /// An arrow lying flat on it, `size` long and never longer than its line: its tip and the two
    /// corners of its foot. None with no length.
    pub fn arrow(&self, [tip, from]: [Vec3; 2], size: f64) -> Option<[Vec3; 3]> {
        let back = (from - tip).normalized()?;
        let foot = tip + back * size.min(tip.dist(from));
        let half = self.toward().cross(back) * (size * 0.18);
        Some([tip, foot + half, foot - half])
    }
}

impl Place {
    fn on(sheet: &Sheet, level: Vec3) -> Self {
        let middle = at_depth(sheet.middle, level, sheet.toward());
        Self {
            sheet: Sheet { middle, ..*sheet },
            lines: Vec::new(),
            arrows: Vec::new(),
            seen: Vec::new(),
        }
    }

    /// Moved `off` toward its reader; what it is seen by stays.
    #[must_use]
    pub fn raised(mut self, off: f64) -> Self {
        let by = self.sheet.toward() * off;
        self.sheet.middle += by;
        self.lines.iter_mut().flatten().for_each(|p| *p += by);
        self.arrows.iter_mut().flatten().for_each(|p| *p += by);
        self
    }
}

/// The front of a box given as it reads, lower left first and round: toward its reader, of no set
/// length.
pub fn front([bl, br, _, tl]: [Vec3; 4]) -> Vec3 {
    (br - bl).cross(tl - bl)
}

/// Whether what faces `out` is seen from its front by one looking along `sight`.
pub fn seen_from_front(out: Vec3, sight: Vec3) -> bool {
    sight.dot(out) < -1e-3
}

/// How far what faces `toward` goes off its face when the view that faces `front` slides `off`
/// along it: the same way out of the part.
pub fn slid_along(toward: Vec3, front: Vec3, off: Vec3) -> Vec3 {
    toward * off.dot(front.normalized().unwrap_or(toward))
}

/// Whether what faces `out` is looked at straight along `axis`, from its front.
pub fn faces_along(out: Vec3, axis: Vec3) -> bool {
    out.normalized().is_some_and(|n| n.dot(axis) >= ALONG)
}

/// Whether each arrow, its tip and where it comes from, runs along `axis`, either way.
pub fn arrows_along(arrows: &[[Vec3; 2]], axis: Vec3) -> bool {
    let along = |[tip, from]: &[Vec3; 2]| {
        (*tip - *from)
            .normalized()
            .is_some_and(|d| parallel_within(d, axis, ALONG))
    };
    arrows.iter().all(along)
}

/// The direction `v` given in the axes `x` and `z` (and the one square to both), as a unit vector.
pub fn direction_in(x: Vec3, z: Vec3, v: [f64; 3]) -> Option<Vec3> {
    let (x, z) = (x.normalized()?, z.normalized()?);
    (x * v[0] + z.cross(x) * v[1] + z * v[2]).normalized()
}

fn parallel_within(a: Vec3, b: Vec3, least: f64) -> bool {
    a.dot(b).abs() >= least
}

/// Whether two unit vectors lie along one line, either way round.
pub fn parallel(a: Vec3, b: Vec3) -> bool {
    parallel_within(a, b, 1.0 - 1e-9)
}

/// Whether a face with this normal is seen edge on from `n`.
pub fn edge_on(normal: Vec3, n: Vec3) -> bool {
    normal.dot(n).abs() <= 1e-9
}

/// Whether a circle is round about the line through `at` along `axis` with `p` inside it: turning
/// what it is the edge of takes `p` to any other place as far from that line.
pub fn turns_within(rim: &Rim, at: Vec3, axis: Vec3, p: Vec3) -> bool {
    let off = |q: Vec3| {
        let v = q - at;
        (v - axis * v.dot(axis)).len()
    };
    parallel(rim.axis, axis) && off(rim.center) <= SAME_MM && off(p) < rim.radius
}

/// Whether `p` is on the line through `at` along `axis`.
pub fn on_line(p: Vec3, at: Vec3, axis: Vec3) -> bool {
    let v = p - at;
    (v - axis * v.dot(axis)).len() <= SAME_MM
}

/// Whether two points are the same.
pub fn same_point(a: Vec3, b: Vec3) -> bool {
    a.dist(b) <= SAME_MM
}

/// The outermost rim toward `n` of those square to it.
pub fn outermost(rims: impl Iterator<Item = Rim>, n: Vec3) -> Option<Rim> {
    rims.filter(|r| parallel(r.axis, n))
        .max_by(|a, b| a.center.dot(n).total_cmp(&b.center.dot(n)))
}

/// The other end of a hole whose rims are `rims`, from its place `at` that faces `out`; none for
/// one with no end there.
pub fn far_end(rims: impl Iterator<Item = Rim>, at: Vec3, out: Vec3) -> Option<Vec3> {
    let far = outermost(rims.filter(|r| on_line(r.center, at, r.axis)), -out)?.center;
    ((at - far).dot(out) > SAME_MM).then_some(far)
}

/// The sheet the size of a round with these rims is put on: its own when that sees the round end
/// on, else one facing the round, the callout just outside it. None with no rim.
pub fn round_sheet(rims: &[Rim], sheet: Sheet) -> Option<Sheet> {
    let first = rims.first()?;
    if rims.iter().any(|r| parallel(r.axis, sheet.toward())) {
        return Some(sheet);
    }
    // Read upright: up is the model's, or its back for a round looked down on.
    let up = if first.axis.z.abs() < 0.9 {
        Vec3::Z
    } else {
        Vec3::Y
    };
    let up = (up - first.axis * up.dot(first.axis)).normalized()?;
    let right = up.cross(first.axis);
    // As the callout lay: its longer side along what it reads.
    let (wide, high) = (sheet.wide.max(sheet.high), sheet.wide.min(sheet.high));
    let middle = first.center
        + right * (first.radius + high * 1.5 + wide * 0.5)
        + up * (first.radius + high);
    Some(Sheet {
        right,
        up,
        middle,
        wide,
        high,
    })
}

/// Points round a circle square to the sheet, `off` toward its reader.
fn round_points(center: Vec3, radius: f64, sheet: &Sheet, count: usize, off: f64) -> Vec<Vec3> {
    let lift = sheet.toward() * off;
    (0..count)
        .map(|k| {
            let (s, c) = crate::det::sin_cos(TAU * k as f64 / count as f64);
            center + (sheet.right * c + sheet.up * s) * radius + lift
        })
        .collect()
}

/// `p` moved along `n` to the depth of `to`.
pub fn at_depth(p: Vec3, to: Vec3, n: Vec3) -> Vec3 {
    p + n * (to - p).dot(n)
}

/// A leader from a circle to the callout: its line and arrow.
fn leader(place: &mut Place, center: Vec3, radius: f64) {
    let sheet = place.sheet;
    let middle = sheet.middle;
    let Some(way) = (middle - center).normalized() else {
        return;
    };
    // To the nearer end of the callout, a letter's height off it.
    let side = if (center - middle).dot(sheet.right) < 0.0 {
        -1.0
    } else {
        1.0
    };
    let gap = sheet.wide.min(sheet.high) * 0.3;
    let end = middle + sheet.right * (side * (sheet.wide * 0.5 + gap));
    let from = (end - center).normalized().unwrap_or(way);
    let rim = center + from * radius;
    if (end - center).len() > radius {
        place.lines.push(vec![rim, end]);
        place.arrows.push([rim, end]);
    }
}

/// How far `p` is outside a circle as the sheet sees it; less than 0 inside.
fn outside(rim: &Rim, p: Vec3, n: Vec3) -> f64 {
    let across = p - rim.center;
    (across - n * across.dot(n)).len() - rim.radius
}

/// The rim a callout's leader ends at, or inside, of those the sheet sees end on. The end at the
/// words points at nothing. None when rounds on two axes are about as near an end.
pub fn rim_pointed_at(rims: &[Rim], sheet: &Sheet, leader: &[Vec3]) -> Option<Rim> {
    let n = sheet.toward();
    let letter = sheet.wide.min(sheet.high);
    let at_words = |p: &Vec3| {
        let off = |d: Vec3| (*p - sheet.middle).dot(d).abs() - sheet.half(d);
        off(sheet.right) <= letter * AT_WORDS && off(sheet.up) <= letter * AT_WORDS
    };
    // A leader too short to tell its two ends apart by that is all there is to go by.
    let tips: Vec<Vec3> = leader.iter().copied().filter(|p| !at_words(p)).collect();
    let ends = if tips.is_empty() { leader } else { &tips };
    let near = letter * AT_RIM;
    let gap = |r: &Rim| {
        ends.iter()
            .map(|p| outside(r, *p, n))
            .filter(|d| *d <= near)
            .map(f64::abs)
            .min_by(f64::total_cmp)
    };
    let within: Vec<(Rim, f64)> = rims
        .iter()
        .filter(|r| parallel(r.axis, n))
        .filter_map(|r| Some((*r, gap(r)?)))
        .collect();
    let (rim, least) = *within.iter().min_by(|a, b| a.1.total_cmp(&b.1))?;
    let unsure = within
        .iter()
        .any(|(r, d)| *d < least * 2.0 + letter * 0.25 && !on_line(r.center, rim.center, n));
    (!unsure).then_some(rim)
}

/// The rim a callout stands nearest to, of those the sheet sees end on. `plainly`: none when
/// another is about as near.
pub fn nearest_rim(rims: &[Rim], sheet: &Sheet, plainly: bool) -> Option<Rim> {
    let n = sheet.toward();
    let near = |r: &Rim| outside(r, sheet.middle, n).max(0.0);
    let own = || rims.iter().copied().filter(|r| parallel(r.axis, n));
    let nearest = own().min_by(|a, b| near(a).total_cmp(&near(b)))?;
    let far = near(&nearest) * 1.5 + sheet.wide.min(sheet.high) * 0.5;
    let unsure = plainly && own().any(|r| !on_line(r.center, nearest.center, n) && near(&r) < far);
    (!unsure).then_some(nearest)
}

/// How many rounds these rims are of: the ones on one line are one.
pub fn count_rounds(rims: &[Rim]) -> usize {
    let mut apart: Vec<&Rim> = Vec::new();
    for rim in rims {
        if !apart
            .iter()
            .any(|h| parallel(h.axis, rim.axis) && on_line(rim.center, h.center, h.axis))
        {
            apart.push(rim);
        }
    }
    apart.len()
}

/// The place of a round's size, its rims given: at the one its callout's `leader` ends at on the
/// print, else the one it plainly stands nearest to, on its end toward the reader, with a leader.
/// `any`: it is for every one of them, so the nearest does. None where neither tells which: a right
/// size on the wrong hole looks right.
pub fn round_place(rims: &[Rim], sheet: Sheet, leader_ends: &[Vec3], any: bool) -> Option<Place> {
    let n = sheet.toward();
    let nearest =
        rim_pointed_at(rims, &sheet, leader_ends).or_else(|| nearest_rim(rims, &sheet, !any))?;
    let own = rims.iter().copied().filter(|r| parallel(r.axis, n));
    let rim = outermost(own.filter(|r| on_line(r.center, nearest.center, n)), n)?;
    let mut place = Place::on(&sheet, rim.center);
    leader(&mut place, rim.center, rim.radius);
    place.seen.push(round_points(
        rim.center, rim.radius, &sheet, RIM_POINTS, OFF_MM,
    ));
    Some(place)
}

/// The place of a bolt circle round `origin`: the circle over the highest of its `holes`, with a
/// leader.
pub fn ring_place(origin: Vec3, radius: f64, holes: &[Rim], sheet: Sheet) -> Option<Place> {
    let n = sheet.toward();
    let level = holes
        .iter()
        .map(|h| h.center)
        .max_by(|a, b| a.dot(n).total_cmp(&b.dot(n)))?;
    let center = at_depth(origin, level, n);
    let mut place = Place::on(&sheet, level);
    let mut ring = round_points(center, radius, &sheet, RING_POINTS, 0.0);
    ring.extend(ring.first().copied());
    place.lines.push(ring);
    leader(&mut place, center, radius);
    let seen = holes
        .iter()
        .flat_map(|h| round_points(h.center, h.radius, &sheet, 3, OFF_MM));
    place.seen.push(seen.take(MAX_SEEN).collect());
    Some(place)
}

impl End {
    /// A face's, from points of its edges: seen by its points nearest the reader first.
    pub fn of_face(from: Vec<Vec3>, sheet: &Sheet) -> Option<Self> {
        let n = sheet.toward();
        let mut seen = from.clone();
        seen.sort_by(|a, b| b.dot(n).total_cmp(&a.dot(n)));
        seen.truncate(MAX_SEEN);
        for p in &mut seen {
            *p += n * OFF_MM;
        }
        (!from.is_empty()).then_some(Self { from, seen })
    }

    /// A hole's: measured from its middle, seen by its rim.
    pub fn of_hole(hole: Rim, sheet: &Sheet) -> Self {
        let seen = round_points(hole.center, hole.radius, sheet, RIM_POINTS, OFF_MM);
        Self {
            from: vec![hole.center],
            seen,
        }
    }

    /// Several faces' at one level, as one.
    pub fn joined(ends: Vec<Self>) -> Option<Self> {
        let mut ends = ends.into_iter();
        let mut all = ends.next()?;
        for end in ends {
            all.from.extend(end.from);
            all.seen.extend(end.seen);
        }
        all.seen.truncate(MAX_SEEN);
        Some(all)
    }

    /// A line nobody sees, such as a turned part's middle.
    pub fn of_axis(at: Vec3) -> Self {
        Self {
            from: vec![at],
            seen: Vec::new(),
        }
    }
}

/// The way from `at` square to a flat face through `point`, when they are `size` apart.
pub fn to_face(at: Vec3, normal: Vec3, point: Vec3, size: f64) -> Option<Vec3> {
    let apart = (point - at).dot(normal);
    ((apart.abs() - size).abs() <= SAME_MM).then(|| normal * apart.signum())
}

/// The ways from `a` to `b` a size between them could be given along: the view's across and up,
/// both when both are that size, else straight.
pub fn ways_along(sheet: &Sheet, a: Vec3, b: Vec3, size: f64) -> Vec<Vec3> {
    let n = sheet.toward();
    let d = b - a;
    let flat = d - n * d.dot(n);
    let way = |w: Vec3| {
        let far = d.dot(w);
        ((far.abs() - size).abs() <= SAME_MM).then(|| w * far.signum())
    };
    let square: Vec<Vec3> = [sheet.right, sheet.up]
        .into_iter()
        .filter_map(way)
        .collect();
    if square.is_empty() {
        return flat.normalized().and_then(way).into_iter().collect();
    }
    square
}

/// From the center line of a round to each hole across it, `size` beside it: a sheet that sees the
/// hole end on has the center line drawn down it. The round is the larger of the two, or it would be
/// the hole's own neighbor and not what a part is measured from.
pub fn beside_center_lines(rims: &[Rim], sheet: &Sheet, size: f64) -> Vec<Span> {
    let n = sheet.toward();
    let across: Vec<&Rim> = rims.iter().filter(|r| edge_on(r.axis, n)).collect();
    let ways = |r: &&Rim| Some((r.axis.cross(n).normalized()?, r.center));
    let lines: Vec<(Vec3, Vec3)> = across.iter().filter_map(ways).collect();
    // A rim with no axis would put the two lists out of step.
    if lines.len() != across.len() {
        return Vec::new();
    }
    let all = Levels::of(&lines);
    let mut spans: Vec<Span> = Vec::new();
    for hole in rims.iter().filter(|r| parallel(r.axis, n)) {
        for levels in &all {
            for (i, back) in levels.from_point(hole.center, size) {
                let here = levels.at.get(i).map_or(&[][..], |l| l.1.as_slice());
                let round = here.iter().filter_map(|k| across.get(*k));
                let Some(round) = round.max_by(|a, b| a.radius.total_cmp(&b.radius)) else {
                    continue;
                };
                if round.radius <= hole.radius {
                    continue;
                }
                let along = round.axis.normalized().unwrap_or(round.axis);
                let from = at_depth(round.center, hole.center, along);
                let span = Span {
                    along: -back,
                    a: End::of_axis(from),
                    b: End::of_hole(*hole, sheet),
                };
                // Both of a hole's rims, and every hole in line with it, are one place.
                if !spans.iter().any(|s| same_place(&s.stand(), &span.stand())) {
                    spans.push(span);
                }
            }
        }
    }
    spans
}

/// Flat faces that look along one direction, by where they stand along it, low to high.
#[derive(Clone, Debug)]
pub struct Levels {
    /// The way they look.
    pub dir: Vec3,
    /// Each level's place along `dir`, and which of the faces are at it.
    pub at: Vec<(f64, Vec<usize>)>,
}

impl Levels {
    /// The levels of flat faces given as their normal and a point.
    pub fn of(flats: &[(Vec3, Vec3)]) -> Vec<Self> {
        let mut all: Vec<Self> = Vec::new();
        for (k, (normal, point)) in flats.iter().enumerate() {
            let k_dir = all.iter().position(|l| parallel(l.dir, *normal));
            let k_dir = k_dir.unwrap_or_else(|| {
                all.push(Self {
                    dir: *normal,
                    at: Vec::new(),
                });
                all.len() - 1
            });
            if let Some(levels) = all.get_mut(k_dir) {
                levels.at.push((point.dot(levels.dir), vec![k]));
            }
        }
        for levels in &mut all {
            levels.at.sort_by(|a, b| a.0.total_cmp(&b.0));
            levels.at.dedup_by(|b, a| {
                let same = (b.0 - a.0).abs() <= SAME_MM;
                if same {
                    a.1.append(&mut b.1);
                }
                same
            });
        }
        all
    }

    /// The level at `at` along them.
    pub fn level(&self, at: f64) -> Option<usize> {
        let near = self.at.partition_point(|l| l.0 < at - SAME_MM);
        let l = self.at.get(near)?;
        ((l.0 - at).abs() <= SAME_MM).then_some(near)
    }

    /// Each two levels `size` apart, the lower first.
    pub fn apart(&self, size: f64) -> Vec<(usize, usize)> {
        let up = |(i, l): (usize, &(f64, Vec<usize>))| Some((i, self.level(l.0 + size)?));
        self.at
            .iter()
            .enumerate()
            .filter_map(up)
            .filter(|(i, j)| i != j)
            .collect()
    }

    /// The levels `size` from `p`, with the way there.
    pub fn from_point(&self, p: Vec3, size: f64) -> Vec<(usize, Vec3)> {
        let here = p.dot(self.dir);
        [1.0, -1.0]
            .into_iter()
            .filter_map(|side| Some((self.level(here + size * side)?, self.dir * side)))
            .collect()
    }
}

impl Span {
    /// What tells it from the others of its size: the way it goes and where its two ends stand along
    /// that. Two holes in line across it are one place: one dimension is for both.
    pub fn stand(&self) -> (Vec3, [f64; 2]) {
        // One way for both senses: its first part plainly not 0 is positive.
        let back = <[f64; 3]>::from(self.along)
            .into_iter()
            .find(|v| v.abs() > NO_PART)
            .is_some_and(|v| v < 0.0);
        let along = if back { -self.along } else { self.along };
        let at = |e: &End| e.from.first().map_or(0.0, |p| p.dot(along));
        let (a, b) = (at(&self.a), at(&self.b));
        (along, [a.min(b), a.max(b)])
    }

    /// The end it has away from `zero`, when its other end is there and it goes along a model axis
    /// the way the callout counts.
    fn end_from(&self, zero: &Zero) -> Option<&End> {
        let axis = <[f64; 3]>::from(self.along)
            .iter()
            .position(|part| part.abs() > 1.0 - 1e-9)?;
        let place = |e: &End| e.from.first().map(|p| <[f64; 3]>::from(*p)[axis]);
        let (a, b, at) = (place(&self.a)?, place(&self.b)?, zero.at[axis]?);
        let from = |here: f64, there: f64| {
            (here - at).abs() <= SAME_MM && (there - at) * zero.toward[axis] >= 0.0
        };
        if from(a, b) {
            Some(&self.b)
        } else {
            from(b, a).then_some(&self.a)
        }
    }

    /// Where its ends stand along it from the callout, and how far off to the side they are.
    fn stands(&self, sheet: &Sheet) -> (f64, f64, f64) {
        let across = sheet.toward().cross(self.along);
        let end = |e: &End| {
            let near = |d: Vec3| {
                e.from
                    .iter()
                    .map(|p| (*p - sheet.middle).dot(d))
                    .min_by(|x, y| x.abs().total_cmp(&y.abs()))
                    .unwrap_or(0.0)
            };
            (near(self.along), near(across).abs())
        };
        let ((a, off_a), (b, off_b)) = (end(&self.a), end(&self.b));
        (a.min(b), a.max(b), (off_a + off_b) * 0.5)
    }
}

/// Whether two spans stand at one place on the part, by what [`Span::stand`] says of each.
pub fn same_place((a, at): &(Vec3, [f64; 2]), (b, stood): &(Vec3, [f64; 2])) -> bool {
    parallel(*a, *b) && at.iter().zip(stood).all(|(x, y)| (x - y).abs() <= SAME_MM)
}

/// How many places these spans are besides those `known`, counted as [`count_spans`] does.
pub fn count_spans_besides(spans: &[Span], known: &[Span]) -> usize {
    let known: Vec<(Vec3, [f64; 2])> = known.iter().map(Span::stand).collect();
    let apart = |s: &&Span| !known.iter().any(|k| same_place(k, &s.stand()));
    count_spans(&spans.iter().filter(apart).cloned().collect::<Vec<_>>())
}

/// How many places these spans are, one told twice or either way round being one.
pub fn count_spans(spans: &[Span]) -> usize {
    let mut apart: Vec<(Vec3, [f64; 2])> = Vec::new();
    for stand in spans.iter().map(Span::stand) {
        if !apart.iter().any(|s| same_place(s, &stand)) {
            apart.push(stand);
        }
    }
    apart.len()
}

/// A line of a callout's that passes by its words: over, under or beside them, or straight on from
/// them. A witness line, off at the end of the dimension, is not one.
struct ByWords {
    /// The way it runs.
    way: Vec3,
    /// Its two ends along that way from the words' middle, low first.
    ends: [f64; 2],
    /// How far off to the side it passes.
    off: f64,
}

fn by_words(sheet: &Sheet, lines: &[Vec3]) -> Vec<ByWords> {
    let letter = sheet.wide.min(sheet.high);
    let passes = |pair: &[Vec3]| {
        let &[p, q] = pair else { return None };
        let way = (q - p).normalized().filter(|_| p.dist(q) > letter * 0.2)?;
        let across = sheet.toward().cross(way);
        let (u, w) = ((p - sheet.middle).dot(way), (q - sheet.middle).dot(way));
        let off = (p - sheet.middle).dot(across);
        (off.abs() <= sheet.half(across) + letter * BY_WORDS).then_some(ByWords {
            way,
            ends: [u.min(w), u.max(w)],
            off,
        })
    };
    lines.chunks_exact(2).filter_map(passes).collect()
}

/// The ways a callout's own dimension line runs: a line with the words' middle beside it, or two in
/// line with the words between them. Empty when no line says (a leader, an ordinate, none drawn).
pub fn measures_along(sheet: &Sheet, lines: &[Vec3]) -> Vec<Vec3> {
    let letter = sheet.wide.min(sheet.high);
    let near = by_words(sheet, lines);
    let own = |l: &&ByWords| {
        let [lo, hi] = l.ends;
        let on = |o: &ByWords| {
            let same = l.way.dot(o.way);
            let off = if same < 0.0 { -o.off } else { o.off };
            same.abs() >= DRAWN_ALONG && (l.off - off).abs() <= letter * 0.3
        };
        let past = |o: &ByWords| {
            if l.way.dot(o.way) < 0.0 {
                o.ends[1] <= 0.0
            } else {
                o.ends[0] >= 0.0
            }
        };
        (lo <= 0.0 && hi >= 0.0) || (hi <= 0.0 && near.iter().any(|o| on(o) && past(o)))
    };
    near.iter().filter(own).map(|l| l.way).collect()
}

/// Whether a callout's own dimension line runs another way than `along`.
pub fn drawn_another_way(sheet: &Sheet, lines: &[Vec3], along: Vec3) -> bool {
    let ways = measures_along(sheet, lines);
    !ways.is_empty() && !ways.iter().any(|w| w.dot(along).abs() >= DRAWN_ALONG)
}

/// The span the print's own dimension line is drawn between: a line of the callout's, by its words,
/// ends at each of its ends. `lines` are the two ends of each, over the model. None when no line of
/// it says, or two places fit about as well.
pub fn drawn_span<'a>(sheet: &Sheet, spans: &'a [Span], lines: &[Vec3]) -> Option<&'a Span> {
    let letter = sheet.wide.min(sheet.high);
    let score = |s: &Span| -> Option<f64> {
        let (lo, hi, _) = s.stands(sheet);
        // An arrow's line may stop at the back of its head.
        let reach = (letter * ARROW).min((hi - lo) * 0.25);
        // Its witness lines run square to it, and one can be about as long as another size.
        if drawn_another_way(sheet, lines, s.along) {
            return None;
        }
        let mut ends: Vec<(f64, f64)> = Vec::new();
        for l in by_words(sheet, lines) {
            let same = l.way.dot(s.along);
            if same.abs() >= DRAWN_ALONG {
                ends.extend(l.ends.map(|u| (u * same.signum(), l.off * same.signum())));
            }
        }
        let mut best: Option<f64> = None;
        for (u, v) in &ends {
            for (w, x) in &ends {
                let off = (u - lo).abs().max((w - hi).abs());
                if off <= reach && (v - x).abs() <= letter * 0.3 && best.is_none_or(|b| off < b) {
                    best = Some(off);
                }
            }
        }
        best
    };
    let scored: Vec<(&Span, f64)> = spans.iter().filter_map(|s| Some((s, score(s)?))).collect();
    let (best, least) = scored.iter().min_by(|a, b| a.1.total_cmp(&b.1))?;
    let stand = best.stand();
    let unsure = scored
        .iter()
        .any(|(s, off)| *off < least * 2.0 + letter * 0.25 && !same_place(&s.stand(), &stand));
    (!unsure).then_some(*best)
}

/// The round whose size the callout's own dimension line is drawn across, of those the sheet sees
/// from the side: the line ends at both its walls, on it or off its end. None when no line says, or
/// another round on another line has its walls there too, one behind the other.
pub fn rim_drawn_across(rims: &[Rim], sheet: &Sheet, lines: &[Vec3]) -> Option<Rim> {
    let n = sheet.toward();
    let wall_to_wall = |rim: &Rim| {
        let along = rim
            .axis
            .cross(n)
            .normalized()
            .filter(|_| edge_on(rim.axis, n))?;
        let wall = |side: f64| End::of_axis(rim.center + along * (rim.radius * side));
        let span = Span {
            along,
            a: wall(-1.0),
            b: wall(1.0),
        };
        Some((*rim, span))
    };
    let (rims, spans): (Vec<Rim>, Vec<Span>) = rims.iter().filter_map(wall_to_wall).unzip();
    let stand = drawn_span(sheet, &spans, lines)?.stand();
    let mut there = rims
        .iter()
        .zip(&spans)
        .filter(|(_, s)| same_place(&s.stand(), &stand))
        .map(|(rim, _)| *rim);
    let first = there.next()?;
    there
        .all(|r| parallel(r.axis, first.axis) && on_line(r.center, first.center, first.axis))
        .then_some(first)
}

/// The print's zero as a callout counted from it has it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Zero {
    /// Its place along each model axis, where it has one.
    pub at: [Option<f64>; 3],
    /// The way the callout counts from it along each axis: 1, -1, or 0 when not known.
    pub toward: [f64; 3],
    /// Only for a callout whose own line stands at what it is for: nothing else says it counts from
    /// this zero.
    pub at_line: bool,
}

/// How far from the end of an ordinate's line to `end` of a span going `along`, when the line
/// stands at it. The line may step aside to keep clear of the next one: each piece is looked at.
fn drawn_to(sheet: &Sheet, lines: &[Vec3], along: Vec3, end: &End) -> Option<f64> {
    let letter = sheet.wide.min(sheet.high);
    let across = sheet.toward().cross(along);
    let pieces = lines.as_chunks::<2>().0.iter().filter(|[p, q]| {
        (*q - *p)
            .normalized()
            .is_some_and(|way| way.dot(along).abs() <= SQUARE)
    });
    let tip = |[p, q]: &[Vec3; 2]| {
        if p.dist(sheet.middle) > q.dist(sheet.middle) {
            *p
        } else {
            *q
        }
    };
    pieces
        .flat_map(|piece| end.from.iter().map(move |at| *at - tip(piece)))
        .filter(|off| off.dot(along).abs() <= letter * AT_LINE)
        .map(|off| off.dot(across).abs())
        .min_by(f64::total_cmp)
}

/// A place an ordinate could be counted from, by the span its own line stands at one end of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Counted {
    /// The model axis it counts along.
    pub axis: usize,
    /// Where along it the count starts.
    pub from: f64,
    /// Where along it what it is for is.
    pub to: f64,
}

/// The places an ordinate could be counted from: the other end of every span its own line stands at
/// one end of. Empty for a callout with a dimension line of its own, or no line by its words.
pub fn counted_from(sheet: &Sheet, spans: &[Span], lines: &[Vec3]) -> Vec<Counted> {
    let near = by_words(sheet, lines);
    let mut out: Vec<Counted> = Vec::new();
    if !measures_along(sheet, lines).is_empty() {
        return out;
    }
    for s in spans {
        let axis = <[f64; 3]>::from(s.along)
            .iter()
            .position(|part| part.abs() > 1.0 - 1e-9);
        let Some(axis) = axis.filter(|_| near.iter().any(|l| l.way.dot(s.along).abs() <= SQUARE))
        else {
            continue;
        };
        let at = |end: &End| end.from.first().map(|p| <[f64; 3]>::from(*p)[axis]);
        for (end, other) in [(&s.a, &s.b), (&s.b, &s.a)] {
            if let (Some(from), Some(to)) = (at(other), at(end))
                && drawn_to(sheet, lines, s.along, end).is_some()
            {
                out.push(Counted { axis, from, to });
            }
        }
    }
    out
}

/// How many sizes to different places must count from one place for it to be what they are counted
/// from.
const MIN_COUNTED: usize = 3;

/// What the sizes of one view are counted from along each axis, by what each could be: the place
/// more of them agree on than on any other. `print` is the print's own zero: it holds for a view
/// too few sizes tell of, and only where no other place has more of them. Sizes to one place agree
/// on every place that far off, so they count once.
pub fn view_zero(counted: &[Counted], print: [Option<f64>; 3]) -> [Option<f64>; 3] {
    let same = |a: f64, b: f64| (a - b).abs() <= SAME_MM;
    [0, 1, 2].map(|axis| {
        // Each place counted from, with the different places counted to.
        let mut on: Vec<(f64, Vec<f64>)> = Vec::new();
        for c in counted.iter().filter(|c| c.axis == axis) {
            let k = on
                .iter()
                .position(|(from, _)| same(*from, c.from))
                .unwrap_or_else(|| {
                    on.push((c.from, Vec::new()));
                    on.len() - 1
                });
            if let Some((_, ends)) = on.get_mut(k)
                && !ends.iter().any(|to| same(*to, c.to))
            {
                ends.push(c.to);
            }
        }
        let most = on.iter().map(|(_, ends)| ends.len()).max().unwrap_or(0);
        let mut top = on.iter().filter(|(_, ends)| ends.len() == most);
        match (top.next(), top.next()) {
            (Some((from, _)), None) if most >= MIN_COUNTED => Some(*from),
            _ => print[axis].filter(|zero| {
                most == 0
                    || on
                        .iter()
                        .any(|(from, ends)| ends.len() == most && same(*from, *zero))
            }),
        }
    })
}

/// [`view_zero`] of each of a print's views, taken together: a view that tells of none on an axis,
/// where the print gives none either, has the one the other views count from, when all that tell of
/// one agree. A print often gives its 0 in one view only.
pub fn views_zeros(views: &[Vec<Counted>], print: [Option<f64>; 3]) -> Vec<[Option<f64>; 3]> {
    let alone: Vec<[Option<f64>; 3]> = views.iter().map(|on| view_zero(on, print)).collect();
    let shared = [0, 1, 2].map(|axis| {
        let mut told = alone.iter().filter_map(|zero| zero[axis]);
        let first = print[axis].or_else(|| told.next())?;
        told.all(|z| print[axis].is_some() || (z - first).abs() <= SAME_MM)
            .then_some(first)
    });
    views.iter().map(|on| view_zero(on, shared)).collect()
}

/// The span counted from the print's zero: the one with an end there and the other on the side the
/// callout counts to. Its line, when it has one by its words, comes from what it is for, square to
/// the way it counts, so of several places it is the one that line stands at. None when that is
/// none or more than one place.
pub fn span_from_zero<'a>(
    sheet: &Sheet,
    spans: &'a [Span],
    lines: &[Vec3],
    zero: &Zero,
) -> Option<&'a Span> {
    let near = by_words(sheet, lines);
    let own = !measures_along(sheet, lines).is_empty();
    let counts = |s: &Span| {
        if own {
            return !drawn_another_way(sheet, lines, s.along);
        }
        near.is_empty() || near.iter().any(|l| l.way.dot(s.along).abs() <= SQUARE)
    };
    let counted: Vec<(&Span, &End)> = spans
        .iter()
        .filter(|s| counts(s))
        .filter_map(|s| Some((s, s.end_from(zero)?)))
        .collect();
    let drawn: Vec<(&Span, f64)> = if own || near.is_empty() {
        Vec::new()
    } else {
        counted
            .iter()
            .filter_map(|(s, end)| Some((*s, drawn_to(sheet, lines, s.along, end)?)))
            .collect()
    };
    if zero.at_line && drawn.is_empty() {
        return None;
    }
    let nearest = drawn
        .iter()
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(s, _)| *s);
    let first = nearest.or_else(|| counted.first().map(|(s, _)| *s))?;
    let stand = first.stand();
    let one = |s: &Span| same_place(&s.stand(), &stand);
    let alone = if drawn.is_empty() {
        counted.iter().all(|(s, _)| one(s))
    } else {
        drawn.iter().all(|(s, _)| one(s))
    };
    alone.then_some(first)
}

/// The span the callout stands at on the print: between its ends, or nearest to that. None when
/// two are as good as each other, or none is near: the print's own picture shows it then.
pub fn best_span<'a>(sheet: &Sheet, spans: &'a [Span]) -> Option<&'a Span> {
    let score = |s: &Span| {
        let (lo, hi, off) = s.stands(sheet);
        let past = lo.max(-hi).max(0.0);
        // Past its ends by more than it is long and its own words are: not this one's.
        (past <= (hi - lo) + sheet.half(s.along) * 4.0).then_some((past * PAST_ENDS + off, lo, hi))
    };
    let scored: Vec<(&Span, (f64, f64, f64))> =
        spans.iter().filter_map(|s| Some((s, score(s)?))).collect();
    let (best, (least, lo, hi)) = scored.iter().min_by(|a, b| a.1.0.total_cmp(&b.1.0))?;
    let letter = sheet.wide.min(sheet.high);
    let elsewhere = |s: &Span, l: f64, h: f64| {
        // The same two ends told the other way round are the same place.
        let (l, h) = if s.along.dot(best.along) < 0.0 {
            (-h, -l)
        } else {
            (l, h)
        };
        !parallel(s.along, best.along) || (l - lo).abs() > SAME_MM || (h - hi).abs() > SAME_MM
    };
    let unsure = scored
        .iter()
        .any(|(s, (other, l, h))| elsewhere(s, *l, *h) && *other < least * 1.25 + letter * 0.5);
    (!unsure).then_some(*best)
}

/// A distance along `along` from `a` to `b`: its dimension line through the callout, with an
/// extension line to each end, all at the depth of the nearer end.
pub fn between(sheet: &Sheet, along: Vec3, a: &End, b: &End) -> Option<Place> {
    let n = sheet.toward();
    let across = n.cross(along);
    // Measured from each end's point nearest the dimension line, the nearest to the reader of those.
    let nearest = |end: &End| {
        end.from.iter().copied().min_by(|p, q| {
            let far = |p: &Vec3| (*p - sheet.middle).dot(across).abs();
            let close = (far(p) - far(q)).abs() <= SAME_MM;
            if close {
                q.dot(n).total_cmp(&p.dot(n))
            } else {
                far(p).total_cmp(&far(q))
            }
        })
    };
    let (from, to) = (nearest(a)?, nearest(b)?);
    let level = if from.dot(n) >= to.dot(n) { from } else { to };
    let mut place = Place::on(sheet, level);
    let middle = place.sheet.middle;
    // An end's place on the dimension line.
    let on_line = |p: Vec3| middle + along * (p - middle).dot(along);
    let (start, end) = (on_line(from), on_line(to));
    let letter = sheet.wide.min(sheet.high);
    for (p, foot) in [(from, start), (to, end)] {
        let raised = at_depth(p, level, n);
        let Some(way) = (foot - raised)
            .normalized()
            .filter(|_| foot.dist(raised) > letter * 0.5)
        else {
            continue;
        };
        let mut line = vec![raised, foot + way * (letter * 0.4)];
        if p.dist(raised) > SAME_MM {
            line.insert(0, p);
        }
        place.lines.push(line);
    }
    // The dimension line breaks for the callout, and runs out to it when it stands outside.
    let (s, e) = ((start - middle).dot(along), (end - middle).dot(along));
    let half = sheet.half(along) + letter * 0.2;
    let mut run = |from: f64, to: f64| {
        if to - from > 1e-6 {
            place
                .lines
                .push(vec![middle + along * from, middle + along * to]);
        }
    };
    let tail = letter * 1.5;
    // Room for an arrow on each side of the callout, or the arrows point in from outside.
    let inside = if s < -half && e > half {
        (-half - s).min(e - half) > letter * 0.5
    } else {
        e - s > letter * 2.0
    };
    if inside {
        if e <= -half || s >= half {
            run(s, e);
            run(e, -half);
            run(half, s);
        } else {
            run(s, e.min(-half));
            run(s.max(half), e);
        }
        place.arrows.push([start, end]);
        place.arrows.push([end, start]);
    } else {
        run(s - tail, s);
        run(e, e + tail);
        if e + tail < -half {
            run(e + tail, -half);
        }
        if s - tail > half {
            run(half, s - tail);
        }
        place.arrows.push([start, start - along * tail]);
        place.arrows.push([end, end + along * tail]);
    }
    place.seen = [&a.seen, &b.seen]
        .into_iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect();
    Some(place)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A size read across a sheet seen from above, its number at `x`, measured between two points.
    fn callout(x: f64, y: f64) -> Sheet {
        Sheet {
            right: Vec3::X,
            up: Vec3::Y,
            middle: Vec3::new(x, y, 0.0),
            wide: 8.0,
            high: 3.0,
        }
    }

    fn span(from: f64, to: f64, y: f64) -> Span {
        let end = |x: f64| End {
            from: vec![Vec3::new(x, y, 0.0)],
            seen: Vec::new(),
        };
        Span {
            along: Vec3::X,
            a: end(from),
            b: end(to),
        }
    }

    /// A cross hole each side of a bore's center line, and one on it: the size is from the line to
    /// either, not between the two, and the hole's own size is no center line.
    #[test]
    fn a_cross_hole_is_measured_from_the_center_line_on_either_side() {
        let rim = |center: [f64; 3], axis: Vec3, radius: f64| Rim {
            center: center.into(),
            axis,
            radius,
        };
        let front = &Sheet::standard()[1];
        let n = front.toward();
        let bore = [0.0, 80.0].map(|x| rim([x, 0.0, 30.0], Vec3::X, 20.0));
        let holes = [(20.0, 42.0), (20.0, 18.0), (50.0, 30.0)];
        let mut rims = bore.to_vec();
        for (x, z) in holes {
            // Both ends of it.
            rims.extend([-25.0, -15.0].map(|y| rim([x, y, z], n, 3.0)));
        }
        let mut ends: Vec<[f64; 2]> = beside_center_lines(&rims, front, 12.0)
            .iter()
            .map(|s| s.stand().1)
            .collect();
        ends.sort_by(|a, b| a[0].total_cmp(&b[0]));
        assert_eq!(ends, [[18.0, 30.0], [30.0, 42.0]]);
        // 24 between the two is from no center line.
        assert!(beside_center_lines(&rims, front, 24.0).is_empty());
        // Seen along the bore neither is end on.
        assert!(beside_center_lines(&rims, &Sheet::standard()[2], 12.0).is_empty());
        // A smaller round across a hole is not what it is measured from.
        let small = [rim([0.0, 0.0, 30.0], Vec3::X, 2.0), rims[2]];
        assert!(beside_center_lines(&small, front, 12.0).is_empty());
    }

    #[test]
    fn one_of_two_equal_sizes_is_the_one_the_number_stands_at_or_neither() {
        let two = [span(0.0, 40.0, 0.0), span(60.0, 100.0, 0.0)];
        let at = |x: f64, y: f64| best_span(&callout(x, y), &two).map(|s| s.a.from[0].x);
        assert_eq!(at(20.0, -15.0), Some(0.0), "between the first one's ends");
        assert_eq!(at(80.0, -15.0), Some(60.0), "between the second one's");
        assert_eq!(
            at(50.0, -15.0),
            None,
            "halfway between them: the print's own picture shows it"
        );
        // The same ends told the other way round are one place, not two.
        let back = Span {
            along: -Vec3::X,
            ..span(40.0, 0.0, 0.0)
        };
        assert!(best_span(&callout(20.0, -15.0), &[span(0.0, 40.0, 0.0), back]).is_some());
    }

    #[test]
    fn a_leader_and_an_arrow_lie_on_the_sheet_they_are_for() {
        let rim = |z: f64| Rim {
            center: Vec3::new(0.0, 0.0, z),
            axis: Vec3::Z,
            radius: 5.0,
        };
        let place = round_place(&[rim(0.0), rim(12.0)], callout(30.0, 0.0), &[], false).unwrap();
        // On the end toward the reader; from the rim to a little short of the words.
        assert_eq!(place.sheet.middle, Vec3::new(30.0, 0.0, 12.0));
        assert_eq!(
            place.arrows[0],
            [Vec3::new(5.0, 0.0, 12.0), Vec3::new(25.1, 0.0, 12.0)]
        );
        let off = place.clone().raised(3.0);
        assert_eq!(
            (off.sheet.middle.z, off.arrows[0][0].z, off.seen[0][0]),
            (15.0, 15.0, place.seen[0][0])
        );
        let [tip, a, b] = place.sheet.arrow(place.arrows[0], 2.0).unwrap();
        assert_eq!(
            (tip, a.x, a.lerp(b, 0.5)),
            (Vec3::new(5.0, 0.0, 12.0), 7.0, Vec3::new(7.0, 0.0, 12.0))
        );
        assert_eq!(
            far_end([rim(0.0), rim(12.0)].into_iter(), rim(12.0).center, Vec3::Z),
            Some(rim(0.0).center)
        );
        assert_eq!(
            far_end([rim(12.0)].into_iter(), rim(12.0).center, Vec3::Z),
            None
        );
    }

    #[test]
    fn a_leader_tells_a_round_from_the_one_its_words_stand_nearer_to() {
        let rim = |x: f64, z: f64| Rim {
            center: Vec3::new(x, 0.0, z),
            axis: Vec3::Z,
            radius: 5.0,
        };
        // Two holes, each with both its ends.
        let two = [
            rim(0.0, 0.0),
            rim(0.0, 12.0),
            rim(60.0, 0.0),
            rim(60.0, 12.0),
        ];
        assert_eq!(count_rounds(&two), 2);
        // The words by the second, the leader's far end on the first one's rim.
        let sheet = callout(50.0, 12.0);
        let ends = [Vec3::new(45.0, 12.0, 0.0), Vec3::new(3.0, 4.0, 0.0)];
        let at = |r: Option<Rim>| r.map(|r| r.center.x);
        assert_eq!(at(rim_pointed_at(&two, &sheet, &ends)), Some(0.0));
        assert_eq!(at(rim_pointed_at(&two, &sheet, &ends[..1])), None);
        assert_eq!(at(nearest_rim(&two, &sheet, true)), Some(60.0));
        assert_eq!(at(nearest_rim(&two, &callout(30.0, 12.0), true)), None);
        assert!(nearest_rim(&two, &callout(30.0, 12.0), false).is_some());
        let tip = |leader: &[Vec3]| round_place(&two, sheet, leader, false).unwrap().arrows[0][0].x;
        assert!(tip(&ends) < 10.0 && tip(&[]) > 50.0);
        // Between them with no leader, it is on neither, unless it is for both.
        let between = callout(30.0, 12.0);
        assert!(round_place(&two, between, &[], false).is_none());
        assert!(round_place(&two, between, &[], true).is_some());
    }

    #[test]
    fn one_place_told_twice_or_the_other_way_round_is_counted_once() {
        let back = |s: Span| Span {
            along: -s.along,
            a: s.b,
            b: s.a,
        };
        let tilted = |shift: f64| {
            let along = Vec3::new(1.0, -2.0, 0.0).normalized().unwrap();
            let end = |far: f64| End {
                from: vec![along * far],
                seen: Vec::new(),
            };
            Span {
                along,
                a: end(shift),
                b: end(shift + 10.0),
            }
        };
        let one = [
            span(0.0, 40.0, 0.0),
            span(0.0, 40.0, 25.0),
            back(span(0.0, 40.0, 0.0)),
        ];
        assert_eq!(count_spans(&one), 1, "in line across it, and told back");
        assert_eq!(
            count_spans(&[span(0.0, 40.0, 0.0), span(60.0, 100.0, 0.0)]),
            2
        );
        assert_eq!(count_spans(&[tilted(0.0), back(tilted(0.0))]), 1);
        assert_eq!(count_spans(&[tilted(0.0), tilted(30.0)]), 2);
    }

    #[test]
    fn along_the_tool_is_within_a_tenth_of_a_degree() {
        let tilted = |deg: f64| {
            Vec3::new(
                crate::det::sin(deg.to_radians()),
                0.0,
                crate::det::cos(deg.to_radians()),
            )
        };
        assert!(faces_along(tilted(0.1), Vec3::Z) && !faces_along(tilted(0.2), Vec3::Z));
        assert!(!faces_along(-Vec3::Z, Vec3::Z));
        assert!(arrows_along(
            &[[Vec3::Z, Vec3::ZERO], [Vec3::ZERO, Vec3::Z]],
            Vec3::Z
        ));
        assert!(!arrows_along(&[[Vec3::X, Vec3::ZERO]], Vec3::Z));
        assert_eq!(
            direction_in(Vec3::Y, Vec3::Z, [0.0, -2.0, 0.0]),
            Some(Vec3::X)
        );
    }

    /// A view of a stepped part from above, 1 the letters' height a tenth of what it measures.
    fn small(x: f64, y: f64) -> Sheet {
        Sheet {
            wide: 4.0,
            high: 2.0,
            ..callout(x, y)
        }
    }

    #[test]
    fn a_dimension_is_between_the_two_things_its_own_line_ends_at() {
        // Five slots 10 long, and two the other way: the callout stands nearer the third.
        let mut spans: Vec<Span> = (0..5)
            .map(|k| span(f64::from(k) * 14.0, f64::from(k) * 14.0 + 10.0, 0.0))
            .collect();
        let up = |y: f64| Span {
            along: Vec3::Y,
            ..span(0.0, 0.0, y)
        };
        let mut tall = up(0.0);
        tall.b.from = vec![Vec3::new(0.0, 10.0, 0.0)];
        spans.push(tall);
        let sheet = small(34.0, -8.0);
        let line = |a: [f64; 2], b: [f64; 2]| [a, b].map(|[x, y]| Vec3::new(x, y, 0.0));
        let found = |lines: &[Vec3]| {
            drawn_span(&sheet, &spans, lines).map(|s| (s.a.from[0].x, s.along == Vec3::X))
        };
        assert_eq!(found(&[]), None, "nothing drawn, nothing told");
        // Drawn over the fourth, in one piece or two, its arrows' heads apart from it.
        let whole = line([42.0, -8.0], [52.0, -8.0]);
        assert_eq!(found(&whole), Some((42.0, true)));
        let broken = [
            line([42.8, -8.0], [44.0, -8.0]),
            line([50.0, -8.0], [51.2, -8.0]),
        ]
        .concat();
        assert_eq!(found(&broken), Some((42.0, true)));
        // Up the sheet, by its words: the one that way, and not one across.
        let beside = small(23.0, 5.0);
        let up_line = line([20.0, 0.0], [20.0, 10.0]);
        let up_found = drawn_span(&beside, &spans, &up_line).map(|s| s.along == Vec3::X);
        assert_eq!(up_found, Some(false));
        assert_eq!(found(&up_line), None, "nowhere near its words");
        // One end only, or a slanted leader, tells nothing.
        assert_eq!(found(&line([42.0, -8.0], [70.0, -8.0])), None);
        assert_eq!(found(&line([42.0, -8.0], [51.9, -6.0])), None);
    }

    #[test]
    fn a_witness_line_from_a_bore_is_not_the_dimension_line() {
        // A bore 20 up and 20 in from the left: its height is drawn just left of the part, with a
        // witness line from the bore out to it.
        let line = |a: [f64; 2], b: [f64; 2]| [a, b].map(|[x, y]| Vec3::new(x, y, 0.0));
        let across = span(0.0, 20.0, 20.0);
        let mut up = Span {
            along: Vec3::Y,
            ..span(20.0, 20.0, 0.0)
        };
        up.b.from = vec![Vec3::new(20.0, 20.0, 0.0)];
        let sheet = callout(-3.0, 10.0);
        let lines = [
            line([-3.0, 0.0], [-3.0, 7.0]),
            line([-3.0, 13.0], [-3.0, 20.0]),
            line([20.0, 20.0], [-4.0, 20.0]),
            line([-1.0, 0.0], [-4.0, 0.0]),
        ]
        .concat();
        let told = |spans: &[Span]| drawn_span(&sheet, spans, &lines).map(|s| s.along);
        assert_eq!(told(std::slice::from_ref(&across)), None);
        assert_eq!(told(&[across, up]), Some(Vec3::Y));
        assert_eq!(measures_along(&sheet, &lines).len(), 1);
        assert!(drawn_another_way(&sheet, &lines, Vec3::X));
        assert!(!drawn_another_way(&sheet, &lines, Vec3::Y));
        // No line by its words, or a leader's shoulder, says no way.
        assert!(!drawn_another_way(&sheet, &lines[4..], Vec3::X));
        let shoulder = line([1.5, 10.0], [9.0, 10.0]);
        assert!(!drawn_another_way(&sheet, &shoulder, Vec3::Y));
        // Nor is it counted from the zero the other way; an ordinate's line runs square to it.
        let zeros = Zero {
            at: [Some(0.0); 3],
            ..Zero::default()
        };
        let spans = [span(0.0, 20.0, 20.0)];
        assert!(span_from_zero(&sheet, &spans, &lines, &zeros).is_none());
        let ordinate = line([-3.0, 13.0], [-3.0, 20.0]);
        assert!(span_from_zero(&sheet, &spans, &ordinate, &zeros).is_some());
    }

    #[test]
    fn a_length_from_the_zero_face_is_not_the_same_one_further_in() {
        let spans = [
            span(20.0, 32.0, 0.0),
            span(0.0, 12.0, 0.0),
            span(12.0, 24.0, 0.0),
        ];
        let from = |at: [Option<f64>; 3]| {
            let zero = Zero {
                at,
                ..Zero::default()
            };
            span_from_zero(&callout(20.0, -8.0), &spans, &[], &zero).map(|s| s.a.from[0].x)
        };
        assert_eq!(from([Some(0.0), None, None]), Some(0.0));
        assert_eq!(from([Some(12.0), None, None]), None, "two are at it");
        assert_eq!(from([None, Some(0.0), None]), None, "the other way's zero");
        assert_eq!(from([Some(5.0), None, None]), None);
    }

    #[test]
    fn an_ordinate_goes_where_its_own_line_stands() {
        // Counted from a bore at 20: a hole 12 to either side of it, and one more 30 up from the
        // right one.
        let mut far = span(20.0, 32.0, 0.0);
        far.b.from = vec![Vec3::new(32.0, 30.0, 0.0)];
        let spans = [span(8.0, 20.0, 0.0), span(20.0, 32.0, 0.0), far];
        let line = |a: [f64; 2], b: [f64; 2]| [a, b].map(|[x, y]| Vec3::new(x, y, 0.0));
        let to = |sheet: &Sheet, lines: &[Vec3], side: f64| {
            let zero = Zero {
                at: [Some(20.0), None, None],
                toward: [side, 0.0, 0.0],
                at_line: false,
            };
            let s = span_from_zero(sheet, &spans, lines, &zero)?;
            let end = s.end_from(&zero)?.from[0];
            Some([end.x, end.y])
        };
        let over = small(32.0, 40.0);
        assert_eq!(to(&over, &[], 0.0), None, "either side of it");
        // The side it counts to tells, and so does its line; the line tells the hole too.
        assert_eq!(to(&over, &[], -1.0), Some([8.0, 0.0]));
        assert_eq!(
            to(&over, &line([32.0, 38.0], [32.0, 31.0]), 0.0),
            Some([32.0, 30.0])
        );
        assert_eq!(
            to(&over, &line([32.0, 38.0], [32.0, 1.0]), 0.0),
            Some([32.0, 0.0])
        );
        // One that steps aside on its way to its words.
        let aside = small(35.0, 40.0);
        let stepped = [
            line([35.0, 38.0], [35.0, 36.0]),
            line([35.0, 36.0], [32.0, 34.0]),
            line([32.0, 34.0], [32.0, 31.0]),
        ]
        .concat();
        assert_eq!(to(&aside, &stepped, 0.0), Some([32.0, 30.0]));
        assert_eq!(
            to(&aside, &stepped[..2], 0.0),
            None,
            "its line stands at neither"
        );
    }

    #[test]
    fn an_ordinates_line_tells_what_it_could_be_counted_from() {
        let line = |a: [f64; 2], b: [f64; 2]| [a, b].map(|[x, y]| Vec3::new(x, y, 0.0));
        // Twelve from 20 to either side, and twelve further along.
        let spans = [
            span(8.0, 20.0, 0.0),
            span(20.0, 32.0, 0.0),
            span(50.0, 62.0, 0.0),
        ];
        let over = small(32.0, 40.0);
        let to_it = line([32.0, 38.0], [32.0, 1.0]);
        let counted = |axis, from, to| Counted { axis, from, to };
        assert_eq!(
            counted_from(&over, &spans, &to_it),
            [counted(0, 20.0, 32.0)]
        );
        assert!(counted_from(&over, &spans, &[]).is_empty());
        let level = line([20.0, 40.0], [44.0, 40.0]);
        assert!(
            counted_from(&over, &spans, &level).is_empty(),
            "its own dimension line"
        );
        // With only the line to go by, one with no line is told nothing.
        let zero = Zero {
            at: [Some(20.0), None, None],
            at_line: true,
            ..Zero::default()
        };
        let to = |lines: &[Vec3]| span_from_zero(&over, &spans[1..], lines, &zero).is_some();
        assert!(to(&to_it) && !to(&[]) && !to(&line([26.0, 38.0], [26.0, 1.0])));
    }

    #[test]
    fn a_views_sizes_agree_on_what_they_are_counted_from() {
        // Each size to a place, from either side of it.
        let sizes = |to: &[(f64, f64)]| -> Vec<Counted> {
            let both = |&(to, size): &(f64, f64)| {
                [to - size, to + size].map(|from| Counted { axis: 1, from, to })
            };
            to.iter().flat_map(both).collect()
        };
        let told =
            |to: &[(f64, f64)], print: Option<f64>| view_zero(&sizes(to), [None, print, None])[1];
        // Three places counted from 10, whatever the print's own zero is.
        let three = [(15.0, 5.0), (18.0, 8.0), (3.0, 7.0)];
        assert_eq!(told(&three, None), Some(10.0));
        assert_eq!(told(&three, Some(0.0)), Some(10.0));
        // Three sizes to one place agree on both sides of it: that is one, not three.
        let column = [(15.0, 5.0); 3];
        assert_eq!(told(&column, None), None);
        assert_eq!(told(&[&column[..], &three[1..2]].concat(), None), None);
        assert_eq!(told(&column, Some(20.0)), Some(20.0));
        // Two from the edge at 24, one of them to the middle: as far from the print's zero at 0,
        // which the other one speaks against.
        assert_eq!(told(&[(12.0, 12.0), (5.0, 19.0)], Some(0.0)), None);
        assert_eq!(told(&[(12.0, 12.0), (5.0, 5.0)], Some(0.0)), Some(0.0));
        // As many for another place as for the print's zero: the print's; two others over it: none.
        assert_eq!(told(&[(12.0, 12.0)], Some(0.0)), Some(0.0));
        assert_eq!(told(&[(15.0, 5.0)], Some(0.0)), None);
        assert_eq!(told(&[], Some(0.0)), Some(0.0));
    }

    #[test]
    fn a_size_that_is_the_same_across_and_up_goes_both_ways_until_told() {
        let (a, b) = (Vec3::ZERO, Vec3::new(12.0, 12.0, 5.0));
        assert_eq!(ways_along(&small(0.0, 0.0), a, b, 12.0), [Vec3::X, Vec3::Y]);
        assert_eq!(
            ways_along(&small(0.0, 0.0), b, a, 12.0),
            [-Vec3::X, -Vec3::Y]
        );
        assert_eq!(ways_along(&small(0.0, 0.0), a, b, 9.0), []);
        let straight = ways_along(&small(0.0, 0.0), a, Vec3::new(3.0, 4.0, 0.0), 5.0);
        assert!(
            matches!(straight.as_slice(), [d] if (*d - Vec3::new(0.6, 0.8, 0.0)).len() < 1e-12)
        );
    }

    #[test]
    fn flat_faces_are_found_by_how_far_apart_they_stand() {
        let at = |x: f64, n: f64| (Vec3::X * n, Vec3::new(x, 3.0, 1.0));
        // 0, 10 (two faces, one looking back), 20 and one face looking up.
        let flats = [
            at(20.0, 1.0),
            at(0.0, -1.0),
            at(10.0, 1.0),
            at(10.0, -1.0),
            (Vec3::Z, Vec3::ZERO),
        ];
        let all = Levels::of(&flats);
        assert_eq!(all.len(), 2);
        let levels = &all[0];
        assert_eq!(
            levels
                .at
                .iter()
                .map(|(x, f)| (*x, f.len()))
                .collect::<Vec<_>>(),
            [(0.0, 1), (10.0, 2), (20.0, 1)]
        );
        assert_eq!(levels.apart(10.0), [(0, 1), (1, 2)]);
        assert_eq!(levels.apart(0.0), []);
        assert_eq!(
            levels.from_point(Vec3::new(5.0, 0.0, 0.0), 5.0),
            [(1, Vec3::X), (0, -Vec3::X)]
        );
    }

    #[test]
    fn a_view_with_no_zero_has_the_one_its_other_views_agree_on() {
        let from = |from: f64, to: &[f64]| -> Vec<Counted> {
            to.iter()
                .map(|to| Counted {
                    axis: 0,
                    from,
                    to: *to,
                })
                .collect()
        };
        let front = from(5.0, &[15.0, 25.0, 45.0]);
        // Two sizes that could each be counted from either end tell nothing by themselves.
        let section = [from(5.0, &[95.0]), from(95.0, &[5.0])].concat();
        let none = [None; 3];
        let on_x = |views: &[Vec<Counted>], print| -> Vec<Option<f64>> {
            views_zeros(views, print).iter().map(|z| z[0]).collect()
        };
        assert_eq!(view_zero(&section, none)[0], None);
        assert_eq!(
            on_x(&[front.clone(), section.clone()], none),
            [Some(5.0); 2]
        );
        // Another view that counts from another place leaves it untold, and each keeps its own.
        let side = from(7.0, &[17.0, 27.0, 47.0]);
        assert_eq!(
            on_x(&[front.clone(), side, section.clone()], none),
            [Some(5.0), Some(7.0), None]
        );
        // The print's own zero is not outvoted, and a place none of a view's sizes starts at isn't its zero.
        assert_eq!(
            on_x(&[front.clone(), section], [Some(95.0), None, None]),
            [Some(5.0), Some(95.0)]
        );
        assert_eq!(on_x(&[front, from(60.0, &[70.0])], none), [Some(5.0), None]);
    }

    #[test]
    fn a_leader_ends_at_its_arrow_and_not_at_the_hole_its_words_are_beside() {
        let hole = |x: f64| Rim {
            center: Vec3::new(x, 0.0, 0.0),
            axis: Vec3::Z,
            radius: 3.0,
        };
        let holes = [hole(0.0), hole(40.0)];
        // Words right over the second hole, the leader's end at them nearer its rim than the arrow's
        // is to the first.
        let sheet = callout(40.0, 5.5);
        let words = Vec3::new(35.5, 3.0, 0.0);
        let at = |leader: &[Vec3]| rim_pointed_at(&holes, &sheet, leader).map(|r| r.center.x);
        assert_eq!(at(&[Vec3::new(3.6, 0.0, 0.0), words]), Some(0.0));
        // Ends on two rounds alike tell neither.
        assert_eq!(
            at(&[Vec3::new(3.2, 0.0, 0.0), Vec3::new(40.0, -3.1, 0.0)]),
            None
        );
        assert_eq!(
            at(&[Vec3::new(20.0, 0.0, 0.0), words]),
            None,
            "ends at nothing"
        );
    }

    #[test]
    fn a_line_across_a_bore_seen_from_the_side_tells_which_one_it_is() {
        // Bores along Y, so seen as two walls; the line is off their ends, the words over it.
        let bore = |x: f64, z: f64, r: f64| Rim {
            center: Vec3::new(x, -20.0, z),
            axis: Vec3::Y,
            radius: r,
        };
        let sheet = callout(40.0, 12.0);
        let line = |from: f64, to: f64| [Vec3::new(from, 10.0, 0.0), Vec3::new(to, 10.0, 0.0)];
        let of = |rims: &[Rim], lines: &[Vec3]| {
            rim_drawn_across(rims, &sheet, lines).map(|r| (r.center.x, r.radius))
        };
        let two = [bore(40.0, 0.0, 12.0), bore(80.0, 0.0, 12.0)];
        assert_eq!(of(&two, &line(28.0, 52.0)), Some((40.0, 12.0)));
        // Its other end of the same bore is one place, however far along.
        let mut far = bore(40.0, 0.0, 12.0);
        far.center.y = 5.0;
        let both_ends = [two[0], far, two[1]];
        assert_eq!(of(&both_ends, &line(28.0, 52.0)), Some((40.0, 12.0)));
        // Drawn to one wall only, to neither, or not drawn: it doesn't say.
        assert_eq!(of(&two, &line(28.0, 40.0)), None);
        assert_eq!(of(&two, &line(48.0, 72.0)), None);
        assert_eq!(of(&two, &[]), None);
        // One bore behind the other shows the same two walls.
        assert_eq!(
            of(&[two[0], bore(40.0, -30.0, 12.0)], &line(28.0, 52.0)),
            None
        );
        // Seen end on, a circle has no walls to end at.
        let round = Rim {
            axis: Vec3::Z,
            ..two[0]
        };
        assert_eq!(of(&[round], &line(28.0, 52.0)), None);
    }
}
