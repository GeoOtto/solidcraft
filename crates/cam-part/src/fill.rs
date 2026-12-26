//! Triangles for a flat face left without any, from the edges of the facets round it.
//!
//! A face the mesher gives nothing, or whose triangles do not join up with its neighbours', leaves
//! a gap in the mesh. Beside one no facet tells a side: every point is asked of a ray through the
//! whole mesh, and near the gap's edges of the exact part. A big flat face takes most of a part's
//! moves with it, and a check of a contour along it hardly gets on.
//! What is left of the mesh ends all round the gap in nodes of the face's own edges, so the flat
//! region between those is as good as any triangles the mesher makes of the face.

use std::collections::{BTreeMap, HashMap};

use solidcraft_kernel::tessellate::triangulate_planar;
use solidcraft_math::{Vec3, Vec3Geom};

use crate::Member;
use crate::flat::Flat;
use crate::whole::EDGE_CHORD;

/// The mesh round the gaps: its nodes, and every edge a triangle has with no triangle on its other
/// side, turned the way a triangle filling the gap has it.
pub(crate) struct Gap<'a> {
    pub(crate) nodes: &'a [Vec3],
    pub(crate) rim: Vec<[u32; 2]>,
    /// How far a node may stand off the face it is on.
    pub(crate) off: &'a dyn Fn(Vec3) -> f64,
}

/// The triangles that fill faces, and the nodes they have beyond the mesh's own.
#[derive(Default)]
pub(crate) struct Filled {
    pub(crate) nodes: Vec<Vec3>,
    /// Each with the face it is on.
    pub(crate) triangles: Vec<([u32; 3], u32)>,
}

/// Fills those of the faces `bare` of `m` that are flat and whose gap closes; the rest stay bare.
pub(crate) fn fill(m: &Member, bare: &[usize], gap: &Gap<'_>) -> Filled {
    let flats: Vec<(usize, &Flat)> = bare.iter().filter_map(|&i| Some((i, m.bounds.get(i)?.flat.get()?))).collect();
    let mut filled = Filled::default();
    if flats.is_empty() || gap.rim.is_empty() {
        return filled;
    }
    let at = |n: u32| gap.nodes.get(n as usize).copied();
    // Each open edge is of the face it lies along the best: beside a corner it is near two.
    let mut own: BTreeMap<usize, Vec<Vec<u32>>> = BTreeMap::new();
    for &[a, b] in &gap.rim {
        let (Some(p), Some(q)) = (at(a), at(b)) else { continue };
        let middle = (p + q) * 0.5;
        let along = |flat: &Flat| {
            let far = |p: Vec3| flat.off_edges(p);
            (far(p) <= (gap.off)(p) && far(q) <= (gap.off)(q)).then(|| far(p) + far(q) + far(middle))
        };
        let best = flats.iter().filter_map(|&(i, flat)| Some((along(flat)?, i))).min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, i)) = best {
            own.entry(i).or_default().push(vec![a, b]);
        }
    }
    let shared = shared_edges(m, &flats, gap, &mut filled.nodes);
    let nodes = |n: u32| at(n).or_else(|| filled.nodes.get((n as usize).checked_sub(gap.nodes.len())?).copied());
    for (i, flat) in flats {
        let edges = own.remove(&i).unwrap_or_default();
        let between: Vec<&Vec<u32>> = shared.iter().filter(|(faces, _)| faces.contains(&i)).map(|(_, line)| line).collect();
        if let (Some(triangles), Ok(face)) = (one(flat, edges, &between, &nodes), u32::try_from(i)) {
            filled.triangles.extend(triangles.into_iter().map(|t| (t, face)));
        }
    }
    filled
}

/// The edges between two of `flats`, which no facet runs along: each with its two faces, as the
/// nodes along it, its ends the mesh's own nodes there (a corner only bare faces meet in has none)
/// and the rest added to `more`.
fn shared_edges(m: &Member, flats: &[(usize, &Flat)], gap: &Gap<'_>, more: &mut Vec<Vec3>) -> Vec<([usize; 2], Vec<u32>)> {
    let is_flat = |f: u32| flats.iter().map(|f| f.0).find(|&i| i == f as usize);
    let between: Vec<(usize, [usize; 2])> = (m.body.record().edges.iter().enumerate())
        .filter_map(|(e, edge)| match edge.uses.as_slice() {
            [a, b] if a.face != b.face => Some((e, [is_flat(a.face)?, is_flat(b.face)?])),
            _ => None,
        })
        .collect();
    if between.is_empty() {
        return Vec::new();
    }
    let Ok(lines) = m.body.edge_polylines(EDGE_CHORD) else { return Vec::new() };
    let mut ends: Vec<u32> = gap.rim.iter().flatten().copied().collect();
    ends.sort_unstable();
    ends.dedup();
    let nearest = |p: Vec3| {
        let far = ends.iter().filter_map(|&n| Some((gap.nodes.get(n as usize)?.dist(p), n)));
        far.min_by(|a, b| a.0.total_cmp(&b.0)).filter(|(d, _)| *d <= (gap.off)(p)).map(|(_, n)| n)
    };
    let mut corner_nodes: BTreeMap<u32, Option<u32>> = BTreeMap::new();
    let mut out = Vec::new();
    for (e, faces) in between {
        let Some([first, inner @ .., last]) = lines.get(e).map(Vec::as_slice) else { continue };
        let Some(corners) = m.body.record().edges.get(e).map(|e| e.vertices) else { continue };
        let mut corner = |v: u32, p: Vec3| {
            let new = || {
                let n = u32::try_from(gap.nodes.len() + more.len()).ok()?;
                more.push(p);
                Some(n)
            };
            *corner_nodes.entry(v).or_insert_with(|| nearest(p).or_else(new))
        };
        let (Some(a), Some(b)) = (corner(corners[0], *first), corner(corners[1], *last)) else { continue };
        let from = gap.nodes.len() + more.len();
        let Ok(inside) = (from..from + inner.len()).map(u32::try_from).collect::<Result<Vec<u32>, _>>() else { continue };
        more.extend(inner);
        out.push((faces, [vec![a], inside, vec![b]].concat()));
    }
    out
}

/// The triangles of `flat`, whose gap runs along the directed `edges` and, where those leave off,
/// one or other way along the lines `between`: `None` unless they close into loops that hold as
/// much as the face does.
fn one(flat: &Flat, edges: Vec<Vec<u32>>, between: &[&Vec<u32>], nodes: &dyn Fn(u32) -> Option<Vec3>) -> Option<Vec<[u32; 3]>> {
    let mut from: HashMap<u32, Vec<u32>> = HashMap::with_capacity(edges.len());
    let mut starts = Vec::with_capacity(edges.len());
    for e in edges {
        let start = *e.first()?;
        starts.push(start);
        // Two ways on from one node: which goes with which can't be said.
        if from.insert(start, e).is_some() {
            return None;
        }
    }
    let mut between: Vec<Vec<u32>> = between.iter().map(|&l| l.clone()).collect();
    let mut loops: Vec<Vec<u32>> = Vec::new();
    for start in starts {
        let Some(mut next) = from.remove(&start) else { continue };
        let mut round: Vec<u32> = Vec::new();
        loop {
            let end = *next.last()?;
            next.pop();
            round.extend(next);
            if end == start {
                break;
            }
            next = match from.remove(&end) {
                Some(e) => e,
                None => {
                    let k = between.iter().position(|l| l.first() == Some(&end) || l.last() == Some(&end))?;
                    let mut line = between.swap_remove(k);
                    if line.first() != Some(&end) {
                        line.reverse();
                    }
                    line
                }
            };
        }
        loops.push(round);
    }
    // Round a hole whose wall is bare too no facet runs, and what a small one holds is within what
    // a long outline may be off.
    if !between.is_empty() || loops.len() != flat.loops() {
        return None;
    }
    let flat_of = |l: &Vec<u32>| l.iter().map(|&n| Some(flat.over(nodes(n)?))).collect::<Option<Vec<[f64; 2]>>>();
    let mut outlines: Vec<(f64, Vec<u32>, Vec<[f64; 2]>)> =
        loops.into_iter().map(|l| flat_of(&l).map(|at| (area(&at), l, at))).collect::<Option<_>>()?;
    let held: f64 = outlines.iter().map(|o| o.0).sum();
    // As much as the face, to what its outline may be off all along and to what the mesh's own
    // chords cut off its curved edges.
    let off = |a: u32, b: u32| nodes(a).zip(nodes(b)).map(|(a, b)| a.dist(b) * (flat.loosest() + flat.off_edges((a + b) * 0.5)));
    let round = |l: &[u32]| l.iter().zip(l.iter().cycle().skip(1)).map(|(&a, &b)| off(a, b)).sum::<Option<f64>>();
    let most = outlines.iter().map(|o| round(&o.1)).sum::<Option<f64>>()?;
    if !((held.abs() - flat.area()).abs() <= most + 1e-9) {
        return None;
    }
    // Seen from outside the part the outer loop runs left; from the other side of the plane right.
    if held < 0.0 {
        for (a, _, at) in &mut outlines {
            *a = -*a;
            at.iter_mut().for_each(|p| p.swap(0, 1));
        }
    }
    outlines.sort_by(|a, b| b.0.total_cmp(&a.0));
    if outlines.iter().filter(|o| o.0 > 0.0).count() != 1 {
        return None;
    }
    let names: Vec<u32> = outlines.iter().flat_map(|o| o.1.iter().copied()).collect();
    let loops: Vec<Vec<[f64; 2]>> = outlines.into_iter().map(|o| o.2).collect();
    let (points, triangles) = triangulate_planar(&loops).ok()?;
    if points.len() != names.len() {
        return None;
    }
    let named = |t: [u32; 3]| Some([*names.get(t[0] as usize)?, *names.get(t[1] as usize)?, *names.get(t[2] as usize)?]);
    triangles.into_iter().map(named).collect()
}

/// What a loop holds, above zero where it runs left.
fn area(at: &[[f64; 2]]) -> f64 {
    let Some(&o) = at.first() else { return 0.0 };
    let each = at.windows(2).filter_map(|w| if let &[a, b] = w { Some((a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])) } else { None });
    each.sum::<f64>() / 2.0
}
