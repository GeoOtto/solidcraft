//! A finishing toolpath's rapids kept out of the stock left before it. Every expected point is
//! worked out by hand from the stock shapes given.

use cad_geom::det::DetMath;
use solidcraft_cam_model::{Move, MoveKind, MoveRole};
use solidcraft_cam_toolpath::finish_feed::{Fed, FeedTool, RawTop, StockTops, Unknown, feed_down, feed_into_stock, hops_over_stock};
use solidcraft_cam_toolpath::{Stop, ToolpathError};

struct Given<F: Fn(f64, f64, f64) -> Option<Option<f64>>>(F);

impl<F: Fn(f64, f64, f64) -> Option<Option<f64>>> StockTops for Given<F> {
    fn top_near(&self, x: f64, y: f64, r: f64) -> Option<Option<f64>> {
        (self.0)(x, y, r)
    }
}

fn rapid(to: [f64; 3]) -> Move {
    Move::rapid(to)
}

fn line(to: [f64; 3]) -> Move {
    Move::linear(to, 1000.0, MoveRole::Cut)
}

const CLEAR: f64 = 2.54;

/// A tool of radius 1, with nothing wider over it.
const ONE: [(f64, f64); 1] = [(0.0, 1.0)];

fn feed(moves: &mut Vec<Move>, tops: &dyn StockTops, parts: &[(f64, f64)], offset: f64) -> Fed {
    let ok = |_: [f64; 3], _: [f64; 3]| true;
    feed_into_stock(moves, tops, &FeedTool { parts, part_clear: &ok }, CLEAR, offset, 300.0, Stop::NEVER).unwrap()
}

fn near(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9)
}

/// A thin pin (radius 0.05) at (4.5, 1.0), top 5, the rest flat at 0.
fn pin(x: f64, y: f64, r: f64) -> Option<Option<f64>> {
    Some(Some(if (x - 4.5).det_hypot(y - 1.0) <= 0.05 + r { 5.0 } else { 0.0 }))
}

/// Verify Vera (2026-12-10): a rapid passing a thin pin that falls between two samples is still
/// seen and fed; the first move counts as coming straight down; a rapid just at the stock's top
/// is fed, one well over it is not; with nothing read, every rapid down is fed.
#[test]
fn rapids_near_stock_are_fed_between_samples_and_from_the_first_move() {
    let tops = Given(pin);
    // Radius 1 along x from 0 to 10: samples at whole x. The pin's edge (y 0.95) is under the swept
    // tool, but 1.118 from the samples at x 4 and 5: the disc alone misses it, the half-step reach
    // does not.
    let mut moves = vec![rapid([0.0, 0.0, 4.0]), rapid([10.0, 0.0, 4.0])];
    let fed = feed(&mut moves, &tops, &ONE, 0.3);
    assert_eq!(moves[1].kind, MoveKind::Linear, "{moves:?}");
    assert_eq!(fed.through, Some([0.0, 0.0, 4.0]));
    assert!((fed.through_length - 10.0).abs() < 1e-9);
    let mut moves = vec![rapid([0.0, 0.0, 6.0]), rapid([10.0, 0.0, 6.0])];
    assert_eq!(feed(&mut moves, &tops, &ONE, 0.3), Fed::default());
    let mut moves = vec![rapid([0.0, 0.0, 5.0]), rapid([10.0, 0.0, 5.0])];
    assert_eq!(feed(&mut moves, &tops, &ONE, 0.3).changed, 1);
    // The first move straight to a point in the stock: a rapid to 2.54 over it, then fed.
    let mut moves = vec![rapid([4.5, 1.0, 1.0]), line([6.0, 1.0, 1.0])];
    assert_eq!(feed(&mut moves, &tops, &ONE, 0.3).changed, 1);
    assert!(moves[0].kind == MoveKind::Rapid && near(moves[0].to, [4.5, 1.0, 7.54]), "{moves:?}");
    assert_eq!((moves[1].kind.clone(), moves[1].to, moves[1].feed), (MoveKind::Linear, [4.5, 1.0, 1.0], 300.0));
    // Nothing read: every move down is fed, from where it starts.
    let mut moves = vec![rapid([0.0, 0.0, 30.0]), rapid([0.0, 0.0, 3.0])];
    feed(&mut moves, &Unknown, &ONE, 0.3);
    assert!(moves.iter().all(|m| m.kind == MoveKind::Linear), "{moves:?}");
    // A stand-in for the stock (nothing read, or the raw stock's top) never says the tool cuts
    // stock no roughing took.
    let mut moves = vec![line([0.0, 0.0, 4.0]), rapid([10.0, 0.0, 4.0])];
    let fed = feed(&mut moves, &RawTop(5.0), &ONE, 0.3);
    assert_eq!((fed.changed, fed.through), (1, None));
}

/// A wall's leftover 0.25 thick at x <= 0.25, top 10; flat at 0 beyond.
fn leftover(x: f64, _y: f64, r: f64) -> Option<Option<f64>> {
    Some(Some(if x - r <= 0.25 { 10.0 } else { 0.0 }))
}

/// Verify Vera (2026-12-17): a pass start touching a 0.25 mm leftover on a wall is never rapided
/// down beside it. The tool comes down in a column on the pass's own path, the first point a
/// quarter radius apart whose whole disc is clear of the leftover (x 1.5), and feeds back along
/// the path to the start; with no such column on the path (it climbs at once) and no offset
/// column, the rapid stops 2.54 over the leftover and the rest is fed.
#[test]
fn a_pass_start_touching_a_wall_leftover_is_never_rapided_down_beside_it() {
    let tops = Given(leftover);
    let mut moves = vec![rapid([5.0, 0.0, 20.0]), rapid([1.0, 0.0, 20.0]), rapid([1.0, 0.0, 3.0]), line([1.0, 0.0, 1.0]), line([4.0, 0.0, 1.0])];
    let fed = feed(&mut moves, &tops, &ONE, 0.0);
    assert_eq!(fed.changed, 1, "{moves:?}");
    assert_eq!(fed.through, None);
    let got: Vec<_> = moves.iter().map(|m| (m.kind.clone(), m.to, m.feed)).collect();
    assert_eq!(got.len(), 7, "{got:?}");
    assert!(got[2].0 == MoveKind::Rapid && near(got[2].1, [1.5, 0.0, 20.0]), "{got:?}");
    assert!(got[3].0 == MoveKind::Rapid && near(got[3].1, [1.5, 0.0, 3.0]), "{got:?}");
    assert!(got[4].0 == MoveKind::Linear && near(got[4].1, [1.0, 0.0, 3.0]) && got[4].2 == 300.0, "{got:?}");
    // No rapid ever ends with the tool's disc on the leftover below its top plus 2.54.
    for m in moves.iter().filter(|m| m.kind == MoveKind::Rapid) {
        assert!(m.to[2] >= 12.54 - 1e-9 || m.to[0] - 1.0 > 0.25, "{m:?}");
    }
    // The pass climbs over the start before any clear column, and no offset is given.
    let mut moves = vec![rapid([5.0, 0.0, 20.0]), rapid([1.0, 0.0, 20.0]), rapid([1.0, 0.0, 3.0]), line([1.1, 0.0, 3.5]), line([4.0, 0.0, 3.5])];
    assert_eq!(feed(&mut moves, &tops, &ONE, 0.0).changed, 1);
    let got: Vec<_> = moves.iter().map(|m| (m.kind.clone(), m.to)).collect();
    assert!(got[2].0 == MoveKind::Rapid && near(got[2].1, [1.0, 0.0, 12.54]), "{got:?}");
    assert!(got[3].0 == MoveKind::Linear && near(got[3].1, [1.0, 0.0, 3.0]), "{got:?}");
}

/// Verify Vera's offset column (2026-12-10): with no column on the path, the tool comes down just
/// off the start where the whole disc is clear (0.6 away along +x, the first direction tried)
/// and feeds across onto it, only where that feed keeps off the part.
#[test]
fn with_no_column_on_the_path_the_tool_comes_down_just_off_the_start() {
    let tops = Given(leftover);
    let pass = || vec![rapid([5.0, 0.0, 20.0]), rapid([1.0, 0.0, 20.0]), rapid([1.0, 0.0, 3.0]), line([1.1, 0.0, 3.5])];
    let mut moves = pass();
    assert_eq!(feed(&mut moves, &tops, &ONE, 0.6).changed, 1);
    let got: Vec<_> = moves.iter().map(|m| (m.kind.clone(), m.to)).collect();
    assert!(got[2].0 == MoveKind::Rapid && near(got[2].1, [1.6, 0.0, 20.0]), "{got:?}");
    assert!(got[3].0 == MoveKind::Rapid && near(got[3].1, [1.6, 0.0, 3.0]), "{got:?}");
    assert!(got[4].0 == MoveKind::Linear && near(got[4].1, [1.0, 0.0, 3.0]), "{got:?}");
    // The part is in the way of every feed across: fed down from over the leftover instead.
    let mut moves = pass();
    let blocked = |_: [f64; 3], _: [f64; 3]| false;
    feed_into_stock(&mut moves, &tops, &FeedTool { parts: &ONE, part_clear: &blocked }, CLEAR, 0.6, 300.0, Stop::NEVER).unwrap();
    assert!(near(moves[2].to, [1.0, 0.0, 12.54]) && moves[3].kind == MoveKind::Linear, "{moves:?}");
}

/// Verify Vera (2026-12-19): the plunge column reads every part of the tool. A tool of radius 1
/// with a shank of radius 3 from 2 above its tip comes down to z 5 beside a pin 2.5 off, top 10:
/// the cutting disc misses it, the shank (at z 7 and up) does not, so the rapid stops with the
/// shank 2.54 over the pin, the tip at 10 - 2 + 2.54.
#[test]
fn a_rapid_down_reads_the_shank_where_it_stands_beside_the_stock() {
    let tops = Given(|x: f64, y: f64, r: f64| Some(Some(if (x - 2.5).det_hypot(y) <= r { 10.0 } else { 0.0 })));
    let shank = [(0.0, 1.0), (2.0, 3.0)];
    let mut moves = vec![rapid([0.0, 0.0, 30.0]), rapid([0.0, 0.0, 5.0]), line([0.0, -1.0, 5.0])];
    feed(&mut moves, &tops, &shank, 0.0);
    assert!(near(moves[1].to, [0.0, 0.0, 10.54]) && moves[1].kind == MoveKind::Rapid, "{moves:?}");
    // The same tool without its shank: a rapid all the way.
    let mut moves = vec![rapid([0.0, 0.0, 30.0]), rapid([0.0, 0.0, 5.0]), line([0.0, -1.0, 5.0])];
    assert_eq!(feed(&mut moves, &tops, &ONE, 0.0), Fed::default());
}

/// Verify Vera (2026-12-10): no retract up through uncut stock. A pass that ends in stock no
/// roughing took (top 10, the tip at 2) is fed up out of it to 2.54 over, then rapids, and it is
/// said; one ending beside a wall's leftover, which it just finished, rapids up as before.
#[test]
fn a_retract_is_fed_up_out_of_uncut_stock_and_said() {
    let block = Given(|_x: f64, _y: f64, _r: f64| Some(Some(10.0)));
    let mut moves = vec![line([0.0, 0.0, 2.0]), rapid([0.0, 0.0, 30.0])];
    let fed = feed(&mut moves, &block, &ONE, 0.3);
    assert_eq!(fed.changed, 1);
    assert_eq!(fed.through, Some([0.0, 0.0, 2.0]));
    assert!((fed.through_length - 10.54).abs() < 1e-9, "{fed:?}");
    assert!(moves[1].kind == MoveKind::Linear && near(moves[1].to, [0.0, 0.0, 12.54]) && moves[1].role == MoveRole::Retract, "{moves:?}");
    assert!(moves[2].kind == MoveKind::Rapid && near(moves[2].to, [0.0, 0.0, 30.0]), "{moves:?}");
    // Beside the leftover (the disc reaches it, inside the tool by 0.3 it does not).
    let tops = Given(leftover);
    let mut moves = vec![line([1.1, 0.0, 2.0]), rapid([1.1, 0.0, 30.0])];
    assert_eq!(feed(&mut moves, &tops, &ONE, 0.3), Fed::default());
}

/// Verify Vera on #552: with the stock left unread, a pass may have fed through stock nobody
/// read and ends buried, so its retract never rapids up out of it: fed to the raw top plus the
/// clearance, or with nothing read all the way up. Neither is said (nothing was read).
#[test]
fn a_retract_with_the_stock_unread_is_fed_up_past_the_raw_top_or_all_the_way() {
    let mut moves = vec![line([0.0, 0.0, 2.0]), rapid([0.0, 0.0, 30.0])];
    let fed = feed(&mut moves, &Unknown, &ONE, 0.3);
    assert_eq!((fed.changed, fed.through), (1, None));
    assert_eq!(moves.len(), 2, "{moves:?}");
    assert_eq!((moves[1].kind.clone(), moves[1].to, moves[1].feed, moves[1].role), (MoveKind::Linear, [0.0, 0.0, 30.0], 300.0, MoveRole::Retract));

    let mut moves = vec![line([0.0, 0.0, 2.0]), rapid([0.0, 0.0, 30.0])];
    let fed = feed(&mut moves, &RawTop(5.0), &ONE, 0.3);
    assert_eq!((fed.changed, fed.through), (1, None));
    assert_eq!(moves.len(), 3, "{moves:?}");
    assert_eq!((moves[1].kind.clone(), moves[1].role), (MoveKind::Linear, MoveRole::Retract));
    assert!(near(moves[1].to, [0.0, 0.0, 5.0 + CLEAR]), "{moves:?}");
    assert!(moves[2].kind == MoveKind::Rapid && near(moves[2].to, [0.0, 0.0, 30.0]));

    // Over the raw top already: as it was.
    let mut moves = vec![line([0.0, 0.0, 6.0]), rapid([0.0, 0.0, 30.0])];
    assert_eq!(feed(&mut moves, &RawTop(5.0), &ONE, 0.3), Fed::default());
}

/// Verify Vera on #552 (Sid's 12-10 plate: plunges up to 16 mm into stock no roughing took): a
/// plunge fed down into stock over the tool's end is said, from where the feed starts.
#[test]
fn a_plunge_fed_into_unroughed_stock_is_said() {
    let slab = Given(|_: f64, _: f64, _: f64| Some(Some(10.0)));
    let mut moves = vec![rapid([0.0, 0.0, 30.0]), rapid([0.0, 0.0, -6.0]), line([5.0, 0.0, -6.0])];
    let fed = feed(&mut moves, &slab, &ONE, 0.3);
    assert_eq!(fed.changed, 1, "{moves:?}");
    assert_eq!(fed.through, Some([0.0, 0.0, 10.0 + CLEAR]));
    assert!((fed.through_length - (16.0 + CLEAR)).abs() < 1e-9, "{}", fed.through_length);
    assert!(moves[1].kind == MoveKind::Rapid && near(moves[1].to, [0.0, 0.0, 10.0 + CLEAR]), "{moves:?}");
    assert_eq!((moves[2].kind.clone(), moves[2].role), (MoveKind::Linear, MoveRole::Plunge));

    // Down beside the stock only (a wall leftover the tool's side touches, read away by the
    // offset): fed, not said.
    let mut moves = vec![rapid([1.2, 0.0, 30.0]), rapid([1.2, 0.0, 0.0])];
    let fed = feed(&mut moves, &Given(leftover), &ONE, 0.3);
    assert_eq!(fed.through, None, "{moves:?}");
}

/// A thread mill's or a bore's rapid down stops over the stock where the tool comes down and is
/// fed from there; down a hole already open, beside a wall inside the read's own margin, and every
/// other move, stay as they are. With nothing read the way down is fed, but for the first move.
#[test]
fn a_rapid_down_a_hole_is_fed_from_over_the_stock_still_in_it() {
    let down = || {
        vec![
            rapid([4.5, 1.0, 20.0]),
            rapid([4.5, 1.0, 1.0]),
            line([5.0, 1.0, 1.0]),
            rapid([5.0, 1.0, 20.0]),
            rapid([0.0, 1.0, 20.0]),
            rapid([0.0, 1.0, 0.5]),
        ]
    };
    let mut moves = down();
    assert_eq!(feed_down(&mut moves, &Given(pin), 1.0, 0.3, CLEAR, 300.0), 1);
    let was = down();
    assert_eq!(moves[0], was[0]);
    assert!(moves[1].kind == MoveKind::Rapid && near(moves[1].to, [4.5, 1.0, 5.0 + CLEAR]), "{moves:?}");
    assert_eq!((moves[2].kind.clone(), moves[2].feed, moves[2].role), (MoveKind::Linear, 300.0, MoveRole::Plunge));
    assert!(near(moves[2].to, [4.5, 1.0, 1.0]));
    assert_eq!(moves[3..], was[2..], "the way up, across, and down in the open");
    // The pin's edge .9 off: inside a tool of radius 1, but not .3 in from its edge.
    let beside = || vec![rapid([3.55, 1.0, 20.0]), rapid([3.55, 1.0, 1.0])];
    let mut moves = beside();
    assert_eq!(feed_down(&mut moves, &Given(pin), 1.0, 0.3, CLEAR, 300.0), 0);
    assert_eq!(moves, beside());
    // Coming straight to the depth, it is stopped over the stock too.
    let mut moves = vec![rapid([4.5, 1.0, 1.0])];
    assert_eq!(feed_down(&mut moves, &Given(pin), 1.0, 0.3, CLEAR, 300.0), 1);
    assert!(near(moves[0].to, [4.5, 1.0, 5.0 + CLEAR]) && moves[1].kind == MoveKind::Linear, "{moves:?}");
    let mut moves = down();
    assert_eq!(feed_down(&mut moves, &Unknown, 1.0, 0.0, CLEAR, 300.0), 2);
    assert_eq!((moves[0].kind.clone(), moves[1].kind.clone(), moves[1].to[2]), (MoveKind::Rapid, MoveKind::Linear, 1.0), "{moves:?}");
}

/// A stopped look over the moves is an error, never a toolpath cut short.
#[test]
fn a_stop_ends_the_look_at_the_moves() {
    struct Bare;
    impl StockTops for Bare {
        fn top_near(&self, _: f64, _: f64, _: f64) -> Option<Option<f64>> {
            Some(None)
        }
    }
    let flag = std::sync::atomic::AtomicBool::new(true);
    let mut moves = vec![rapid([0.0, 0.0, 10.0]), line([5.0, 0.0, 10.0])];
    let tool = FeedTool { parts: &ONE, part_clear: &|_, _| true };
    let stopped = feed_into_stock(&mut moves, &Bare, &tool, CLEAR, 0.0, 300.0, Stop::on(&flag));
    assert!(matches!(stopped, Err(ToolpathError::Cancelled)));
}

/// A block `tall` high from 2 off the tool's center in y, the rest flat at 0; the tool: cutter 1
/// round, shank 3 round from 8 over the tip, holder 10 round from 30 over it.
fn block_beside(tall: f64) -> impl StockTops {
    Given(move |_: f64, y: f64, r: f64| Some(Some(if y + r >= 2.0 { tall } else { 0.0 })))
}

const WHOLE: [(f64, f64); 3] = [(0.0, 1.0), (8.0, 3.0), (30.0, 10.0)];

/// Stock beside the cutter that only the wider shank or the holder would meet stops a rapid down
/// where that part is still over it, however low the stock under the cutter is; stock they just
/// clear changes nothing.
#[test]
fn a_rapid_down_sees_stock_only_the_shank_or_the_holder_would_meet() {
    let down = |tops: &dyn StockTops, parts: &[(f64, f64)], y: f64| {
        let mut moves = vec![rapid([0.0, y, 90.0]), rapid([0.0, y, 5.0]), line([0.0, y, 4.0]), line([-9.0, y, 4.0])];
        let blocked = |_: [f64; 3], _: [f64; 3]| false;
        let fed = feed_into_stock(&mut moves, tops, &FeedTool { parts, part_clear: &blocked }, CLEAR, 0.0, 300.0, Stop::NEVER).unwrap();
        let lowest = moves.iter().filter(|m| m.kind == MoveKind::Rapid).map(|m| m.to[2]).fold(f64::MAX, f64::min);
        (fed.changed, lowest)
    };
    // The shank: 20 tall less the 8 it starts at.
    assert_eq!(down(&block_beside(20.0), &WHOLE, 0.0), (1, 12.0 + CLEAR));
    // Only the holder, 5 farther out: 40 tall less its 30.
    assert_eq!(down(&block_beside(40.0), &WHOLE, -5.0), (1, 10.0 + CLEAR));
    // Both reach it: whichever asks for more, the shank here.
    assert_eq!(down(&block_beside(40.0), &WHOLE, 0.0), (1, 32.0 + CLEAR));
    // The shank just over the block with the tip at 5, and the holder over one farther out.
    assert_eq!(down(&block_beside(12.9 - CLEAR), &WHOLE, 0.0), (0, 5.0));
    assert_eq!(down(&block_beside(34.9 - CLEAR), &WHOLE, -5.0), (0, 5.0));
    // A cutter wider than its shank: only the cutter counts, over the whole height.
    let wide = [(0.0, 3.0), (8.0, 1.0)];
    assert_eq!(down(&block_beside(4.0), &wide, 0.0), (1, 4.0 + CLEAR));
    assert_eq!(down(&block_beside(40.0), &wide, -2.0), (0, 5.0));
}

/// A rapid across that brings the shank along the block is fed, one that keeps it over the block is
/// not; a rapid straight up beside the block goes as it did, unless the shank stands in the block.
#[test]
fn rapids_past_a_wall_and_up_beside_it_hold_the_shank_against_it() {
    let past = |z: f64| {
        let mut moves = vec![line([-20.0, 0.0, z]), rapid([20.0, 0.0, z])];
        (feed(&mut moves, &block_beside(20.0), &WHOLE, 0.3).changed, moves[1].kind.clone())
    };
    assert_eq!(past(11.0), (1, MoveKind::Linear));
    assert_eq!(past(12.0 + 0.25), (0, MoveKind::Rapid));
    // Up from a pass that ends at 4, under a block the shank stands over; the block's leftover may
    // reach .3 into the shank.
    let up = |tall: f64, y: f64| {
        let mut moves = vec![line([0.0, y, 4.0]), rapid([0.0, y, 90.0])];
        let fed = feed(&mut moves, &block_beside(tall), &WHOLE, 0.3);
        (fed, moves[1].to[2])
    };
    assert_eq!(up(12.0, 0.0), (Fed::default(), 90.0));
    assert_eq!(up(30.0, -0.8), (Fed::default(), 90.0), "the leftover beside the shank");
    let (fed, out) = up(30.0, 0.0);
    assert_eq!((fed.changed, fed.through, out), (1, Some([0.0, 0.0, 4.0]), 22.0 + CLEAR), "out of the block");
}

/// Stock whose top is known is not looked for under a part that starts over it, and stock that
/// can't be told is never taken for clear.
#[test]
fn a_holder_over_all_the_stock_is_not_looked_under() {
    struct Topped(std::cell::RefCell<Vec<f64>>);
    impl StockTops for Topped {
        fn top_near(&self, _x: f64, _y: f64, r: f64) -> Option<Option<f64>> {
            self.0.borrow_mut().push(r);
            Some(Some(0.0))
        }
        fn highest(&self) -> Option<f64> {
            Some(20.0)
        }
    }
    let tops = Topped(std::cell::RefCell::default());
    let mut moves = vec![rapid([0.0, 0.0, 90.0]), rapid([0.0, 0.0, 5.0]), line([0.0, 0.0, 4.0])];
    assert_eq!(feed(&mut moves, &tops, &WHOLE, 0.0), Fed::default());
    assert_eq!(*tops.0.borrow(), [1.0, 3.0], "the cutter and the shank, not the holder");
    let far = Given(|_: f64, _: f64, r: f64| (r < 5.0).then_some(Some(0.0)));
    let mut moves = vec![rapid([0.0, 0.0, 90.0]), rapid([0.0, 0.0, 5.0]), line([0.0, 0.0, 4.0])];
    let fed = feed(&mut moves, &far, &WHOLE, 0.0);
    assert_eq!((moves[1].kind.clone(), fed.through), (MoveKind::Linear, Some([0.0, 0.0, 90.0])), "{moves:?}");
    // Straight up as well: fed all the way, and said.
    let mut moves = vec![line([0.0, 0.0, 4.0]), rapid([0.0, 0.0, 90.0])];
    let fed = feed(&mut moves, &far, &WHOLE, 0.0);
    assert_eq!((moves[1].kind.clone(), moves[1].to[2], fed.through), (MoveKind::Linear, 90.0, Some([0.0, 0.0, 4.0])), "{moves:?}");
}

/// Low hops against the stock left: passes at z 0 ended at x 0 and x 4, joined at z 1 under a link
/// height of 40, over a floor with .3 on it.
fn hopped(tops: &dyn StockTops, parts: &[(f64, f64)]) -> Vec<Move> {
    let link = |to: [f64; 3]| Move { role: MoveRole::Link, ..rapid(to) };
    let moves = vec![
        rapid([-9.0, 0.0, 40.0]),
        line([0.0, 0.0, 0.0]),
        link([0.0, 0.0, 1.0]),
        link([4.0, 0.0, 1.0]),
        Move::linear([4.0, 0.0, 0.0], 300.0, MoveRole::Plunge),
        line([-9.0, 9.0, 0.0]),
        rapid([-9.0, 9.0, 40.0]),
    ];
    let ok = |_: [f64; 3], _: [f64; 3]| true;
    hops_over_stock(moves, tops, &FeedTool { parts, part_clear: &ok }, 40.0, CLEAR, 1000.0, Stop::NEVER).unwrap()
}

/// How the tool gets from one pass to the next: each move's kind, height and feed.
fn between(moves: &[Move]) -> Vec<(bool, f64, f64)> {
    moves[2..moves.len() - 3].iter().map(|m| (m.kind == MoveKind::Rapid, m.to[2], m.feed)).collect()
}

/// A hop goes `CLEAR` over the stock an operation before left, anywhere under the whole tool, at
/// three times the cutting feed, and in one lift; up over the lot where the stock is too tall to be
/// worth it or can't be told.
#[test]
fn a_low_hop_goes_over_the_stock_left_by_the_tool_before() {
    let across = |z: f64| vec![(true, z, 0.0), (false, z, 3000.0)];
    let floor = Given(|_, _, _| Some(Some(0.3)));
    // Over the start by more than the plunge height: a rapid down to it, too.
    assert_eq!(between(&hopped(&floor, &ONE)), [across(0.3 + CLEAR), vec![(true, CLEAR, 0.0)]].concat());
    assert_eq!(between(&hopped(&Given(|_, _, _| Some(None)), &ONE)), across(1.0), "no stock: as low as it was");
    // A strip a hair wide between the passes, 5 tall: over that.
    let strip = Given(|x: f64, _: f64, r: f64| Some(Some(if (x - 2.013).abs() <= r + 0.001 { 5.0 } else { 0.3 })));
    assert_eq!(between(&hopped(&strip, &ONE)), [across(5.0 + CLEAR), vec![(true, CLEAR, 0.0)]].concat());
    // The same strip 8 to the side is only under the holder, 6 over the tip and 10 round: nothing where
    // the holder is over it all along, and as much higher as it stands over the holder's bottom.
    let beside = |tall: f64| Given(move |_: f64, y: f64, r: f64| Some(Some(if (y - 8.0).abs() <= r { tall } else { 0.3 })));
    let holder = [(0.0, 1.0), (6.0, 10.0)];
    assert_eq!(between(&hopped(&beside(3.0), &holder)), [across(0.3 + CLEAR), vec![(true, CLEAR, 0.0)]].concat());
    assert_eq!(between(&hopped(&beside(9.0), &holder)), [across(9.0 - 6.0 + CLEAR), vec![(true, CLEAR, 0.0)]].concat());
    // Too tall, or not known: the way it always went.
    let up = [(true, 40.0, 0.0), (true, 40.0, 0.0), (true, CLEAR, 0.0)];
    let tall = Given(|x: f64, _: f64, r: f64| Some(Some(if (x - 2.0).abs() <= r { 38.0 } else { 0.3 })));
    assert_eq!(between(&hopped(&tall, &ONE)), up);
    assert_eq!(between(&hopped(&Unknown, &ONE)), up);
    let hidden = Given(|x: f64, _: f64, _: f64| if (x - 2.0).abs() < 0.6 { None } else { Some(Some(0.3)) });
    assert_eq!(between(&hopped(&hidden, &ONE)), up);
}

/// After a low hop the way on to a column beside a wall's leftover is fed, and not taken where it
/// would meet the part or cut the corner of a pass that bends on the way.
#[test]
fn a_column_after_a_low_hop_is_fed_to_and_only_where_the_part_is_clear() {
    // A wall 6 tall whose leftover the start at x 4 touches; 1 on along the pass it is clear.
    let wall = Given(|x: f64, _: f64, r: f64| Some(Some(if x + r > 4.9 { 6.0 } else { 0.0 })));
    let hop = |clear: bool, pass: &[Move]| {
        let mut moves = vec![
            rapid([-9.0, 0.0, 40.0]),
            Move { role: MoveRole::Link, ..Move::linear([4.0, 0.0, 9.0], 3000.0, MoveRole::Link) },
            rapid([4.0, 0.0, 2.6]),
            Move::linear([4.0, 0.0, 0.0], 300.0, MoveRole::Plunge),
        ];
        moves.extend_from_slice(pass);
        let part_clear = move |_: [f64; 3], _: [f64; 3]| clear;
        feed_into_stock(&mut moves, &wall, &FeedTool { parts: &ONE, part_clear: &part_clear }, CLEAR, 0.0, 300.0, Stop::NEVER).unwrap();
        moves
    };
    let straight = [line([3.8, 0.0, 0.0]), line([-4.0, 0.0, 0.0])];
    let aside = hop(true, &straight);
    assert_eq!((aside[2].kind.clone(), aside[2].feed, aside[2].role, aside[2].to[2]), (MoveKind::Linear, 3000.0, MoveRole::Link, 9.0), "{aside:?}");
    assert!(aside[2].to[0] < 4.0 && aside[3].kind == MoveKind::Rapid && aside[3].to[2] == 2.6, "{aside:?}");
    // Else down over the start, the wall's leftover fed through.
    let down = hop(false, &straight);
    assert!(down.iter().skip(2).take(2).all(|m| m.to[0] == 4.0), "{down:?}");
    assert!(down[2].to[2] >= 6.0 + CLEAR - 1e-9, "{down:?}");
    // A pass that bends on the way, by lines or an arc: a clamp may stand inside the bend.
    let arc = MoveKind::Arc { center: [2.5, 0.0, 0.0], normal: [0.0, 0.0, 1.0], ccw: true };
    let bent = [vec![line([3.9, 0.3, 0.0]), line([-4.0, 4.0, 0.0])], vec![Move { kind: arc, ..line([2.5, 1.5, 0.0]) }, line([-4.0, 1.5, 0.0])]];
    for pass in &bent {
        let down = hop(true, pass);
        assert!(down.iter().skip(2).take(2).all(|m| m.to[0] == 4.0 && m.to[1] == 0.0), "{down:?}");
    }
}
