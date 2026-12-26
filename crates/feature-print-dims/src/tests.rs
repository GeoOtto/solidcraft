use super::*;

fn place(id: u32) -> Place {
    Place { id, ..Place::default() }
}

fn drawn(id: u32) -> Place {
    Place { drawn: Drawn::Here, ..place(id) }
}

fn counted(id: u32) -> Place {
    Place { counted: true, ..place(id) }
}

fn dim(number: u32, size: f64, places: &[Place]) -> Dim {
    Dim { number, view: Some(1), size, count: 1, places: places.to_vec(), ..Dim::default() }
}

fn at(places: &[u32], why: Why) -> Answer {
    Answer::At { places: places.to_vec(), why }
}

fn waits(left: &[u32], why: Waits) -> Answer {
    Answer::Waits { left: left.to_vec(), why }
}

#[test]
fn a_dimension_goes_where_the_print_tells_and_else_waits() {
    let dims = [
        dim(1, 10.0, &[place(1), drawn(2)]),
        dim(2, 11.0, &[counted(3), place(4)]),
        dim(3, 12.0, &[place(5), place(6)]),
        dim(4, 13.0, &[place(7)]),
        dim(5, 14.0, &[]),
    ];
    let want = [at(&[2], Why::Drawn), at(&[3], Why::Counted), waits(&[5, 6], Waits::Which), at(&[7], Why::Only), waits(&[], Waits::Nowhere)];
    assert_eq!(settle(&dims), want);
    // Its own line goes before what the view counts from.
    assert_eq!(settle(&[dim(1, 10.0, &[counted(1), drawn(2)])]), [at(&[2], Why::Drawn)]);
}

/// The print can give a size twice in a view, and the model can lack what the print shows.
#[test]
fn the_only_place_left_waits_with_that_place_first() {
    let equal = [dim(1, 10.0, &[place(1), drawn(2)]), dim(2, 10.0, &[place(1), place(2)])];
    assert_eq!(settle(&equal)[1], waits(&[1, 2], Waits::Left));
    let equal = [dim(1, 10.0, &[drawn(1), place(2)]), dim(2, 10.0, &[place(1), place(2)])];
    assert_eq!(settle(&equal)[1], waits(&[2, 1], Waits::Left));
    // One struck, two left: those two first.
    let three = [dim(1, 10.0, &[drawn(1)]), dim(2, 10.0, &[place(1), place(2), place(3)])];
    assert_eq!(settle(&three)[1], waits(&[2, 3, 1], Waits::Which));
}

#[test]
fn only_a_line_or_a_pick_strikes_and_only_in_its_view_and_size() {
    let other = dim(2, 10.0, &[place(1), place(2)]);
    let answer = |first: Dim| settle(&[first, other.clone()]).pop();
    let left = Some(waits(&[2, 1], Waits::Left));
    let which = Some(waits(&[1, 2], Waits::Which));
    assert_eq!(answer(dim(1, 10.0, &[drawn(1)])), left);
    assert_eq!(answer(Dim { picked: Some(1), ..dim(1, 10.0, &[place(1), place(2)]) }), left);
    assert_eq!(answer(dim(1, 10.0, &[counted(1), place(2)])), which);
    assert_eq!(answer(dim(1, 10.0, &[place(1)])), which, "the only one on the part is no line");
    assert_eq!(answer(Dim { view: Some(2), ..dim(1, 10.0, &[drawn(1)]) }), which);
    assert_eq!(answer(Dim { view: None, ..dim(1, 10.0, &[drawn(1)]) }), which);
    assert_eq!(answer(dim(1, 10.5, &[drawn(1)])), which);
    assert_eq!(answer(Dim { typical: true, ..dim(1, 10.0, &[drawn(1)]) }), which);
    assert_eq!(answer(Dim { again: true, ..dim(1, 10.0, &[drawn(1)]) }), which);
}

#[test]
fn what_clashes_waits_and_strikes_nothing() {
    // Two sizes drawn at one place of a view, and a third of the first's size.
    let dims = [dim(1, 10.0, &[drawn(1), place(2)]), dim(2, 10.5, &[drawn(1)]), dim(3, 10.0, &[place(1), place(2)])];
    let both = || Waits::Clash(vec![1, 2]);
    assert_eq!(settle(&dims), [waits(&[1, 2], both()), waits(&[1], both()), waits(&[1, 2], Waits::Which)]);
    // Its lines end at two places, and it is for one.
    assert_eq!(settle(&[dim(4, 10.0, &[drawn(1), drawn(2)])]), [waits(&[1, 2], Waits::Clash(vec![4]))]);
    // For two, or typical, it may be drawn at both; for two it may not at three.
    let both = |count, typical| settle(&[Dim { count, typical, ..dim(4, 10.0, &[drawn(1), drawn(2)]) }]);
    assert_eq!(both(2, false), [at(&[1, 2], Why::Drawn)]);
    assert_eq!(both(1, true), [at(&[1, 2], Why::Drawn)]);
    let three = Dim { count: 2, ..dim(4, 10.0, &[drawn(1), drawn(2), drawn(3)]) };
    assert_eq!(settle(&[three]), [waits(&[1, 2, 3], Waits::Clash(vec![4]))]);
    // The same size twice at one place, or two sizes in two views, is none.
    let twice = settle(&[dim(1, 10.0, &[drawn(1), place(2)]), dim(2, 10.0, &[drawn(1), place(2)])]);
    assert_eq!(twice, [at(&[1], Why::Drawn), at(&[1], Why::Drawn)]);
    let views = settle(&[dim(1, 10.0, &[drawn(1)]), Dim { view: Some(2), ..dim(2, 10.5, &[drawn(1)]) }]);
    assert_eq!(views, [at(&[1], Why::Drawn), at(&[1], Why::Drawn)]);
}

#[test]
fn a_persons_pick_stays_whatever_the_print_shows() {
    let picked = Dim { picked: Some(1), ..dim(1, 10.0, &[place(1), drawn(2)]) };
    let answers = settle(&[picked, dim(2, 10.5, &[drawn(1)])]);
    assert_eq!(answers, [at(&[1], Why::Picked), waits(&[1], Waits::Clash(vec![1, 2]))]);
}

#[test]
fn a_line_that_stands_on_something_else_takes_the_place_away() {
    let off = |id| Place { drawn: Drawn::Elsewhere, ..place(id) };
    assert_eq!(settle(&[dim(1, 10.0, &[off(1)])]), [waits(&[], Waits::Nowhere)]);
    // One left of two: the line says it is not the other, and nothing says it is this one.
    assert_eq!(settle(&[dim(1, 10.0, &[off(1), place(2)])]), [waits(&[2], Waits::Left)]);
    let off_zero = Place { counted: true, ..off(1) };
    assert_eq!(settle(&[dim(1, 10.0, &[off_zero, place(2)])]), [waits(&[2], Waits::Left)]);
}

#[test]
fn a_count_is_for_that_many_places_and_a_cut_list_for_none() {
    let four = |ids: &[u32]| Dim { count: 4, ..dim(1, 10.0, &ids.iter().map(|id| place(*id)).collect::<Vec<_>>()) };
    assert_eq!(settle(&[four(&[1, 2, 3, 4])]), [at(&[1, 2, 3, 4], Why::All)]);
    assert_eq!(settle(&[four(&[1, 2, 3, 4, 5])]), [waits(&[1, 2, 3, 4, 5], Waits::Which)]);
    assert_eq!(settle(&[Dim { cut: true, ..four(&[1, 2, 3, 4]) }]), [waits(&[1, 2, 3, 4], Waits::Which)]);
    assert_eq!(settle(&[Dim { cut: true, ..dim(1, 10.0, &[place(1)]) }]), [waits(&[1], Waits::Which)]);
    // Its leader ends at one of them: it is for the rest too, where the part has no more than that.
    let led = |ids: &[u32]| {
        let mut dim = four(ids);
        dim.places.iter_mut().filter(|p| p.id == 2).for_each(|p| p.drawn = Drawn::Here);
        dim
    };
    assert_eq!(settle(&[led(&[1, 2, 3, 4])]), [at(&[1, 2, 3, 4], Why::Drawn)]);
    assert_eq!(settle(&[led(&[1, 2, 3, 4, 5])]), [at(&[2], Why::Drawn)]);
    assert_eq!(settle(&[Dim { cut: true, ..led(&[1, 2, 3, 4]) }]), [at(&[2], Why::Drawn)]);
    assert_eq!(settle(&[Dim { picked: Some(1), ..led(&[1, 2, 3, 4]) }]), [at(&[1], Why::Picked)]);
    // Cut or not, a line that ends at a place tells it.
    assert_eq!(settle(&[Dim { cut: true, ..dim(1, 10.0, &[drawn(1), place(2)]) }]), [at(&[1], Why::Drawn)]);
}

#[test]
fn the_order_of_the_dimensions_changes_no_answer() {
    // Every kind of place, size, view and mark, from a fixed run of numbers.
    let mut n: u32 = 7;
    let mut next = |below: u32| {
        n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (n >> 16) % below
    };
    for _ in 0..200 {
        let mut dims: Vec<Dim> = (1..=12)
            .map(|number| {
                let places = (0..next(4)).map(|_| Place {
                    id: next(5),
                    drawn: [Drawn::Here, Drawn::Elsewhere, Drawn::Silent, Drawn::Silent][next(4) as usize],
                    counted: next(4) == 0,
                });
                let places = places.collect();
                Dim {
                    number,
                    view: (next(5) > 0).then(|| u64::from(next(2))),
                    size: 10.0 + f64::from(next(2)),
                    count: 1 + next(2) as usize,
                    typical: next(6) == 0,
                    again: next(6) == 0,
                    cut: next(6) == 0,
                    picked: (next(8) == 0).then(|| next(5)),
                    places,
                }
            })
            .collect();
        let by_number = |dims: &[Dim]| -> BTreeMap<u32, Answer> { dims.iter().map(|d| d.number).zip(settle(dims)).collect() };
        let before = by_number(&dims);
        for k in (1..dims.len()).rev() {
            dims.swap(k, next(k as u32 + 1) as usize);
        }
        dims.iter_mut().for_each(|d| d.places.reverse());
        assert_eq!(by_number(&dims), before);
    }
}

/// A size with a line at a place, and another that has it only as the one place of its size.
#[test]
fn two_sizes_that_end_at_one_place_of_a_view_are_named() {
    let dims = [dim(1, 10.0, &[drawn(1), place(2)]), dim(2, 10.2, &[place(1)]), dim(3, 10.0, &[place(3)]), dim(4, 10.0, &[place(3)])];
    assert_eq!(sharing(&dims, &settle(&dims)), [[1, 2]]);
    let apart = [dims[0].clone(), Dim { view: Some(2), ..dims[1].clone() }];
    assert_eq!(sharing(&apart, &settle(&apart)), Vec::<Vec<u32>>::new(), "each in a view of its own");
}
