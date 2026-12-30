use super::*;

const MAZAK: Control<'static> = Control { max: MAZAK_NAME_LEN, short_part: None, letter: None };

fn own(text: &str) -> ProgramName {
    parse_program_name(text).name.expect("a name by the standard")
}

fn files(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

fn rough() -> PostAs {
    PostAs::Try { letter: 'R', number: None }
}

fn post(post_as: PostAs, folder: &[&str], archived: &[&str]) -> Named {
    repost(post_as, folder, archived, folder)
}

/// Posted by a program whose last post wrote `its`, with the toolpaths it still holds.
fn repost(post_as: PostAs, folder: &[&str], archived: &[&str], its: &[&str]) -> Named {
    name_post(post_as, &own("123456-5007-0010_OP50-1A"), &files(folder), &files(archived), None, its_own(&files(its))).expect("a name")
}

/// The files this program's last post wrote.
fn its_own(same_toolpaths: &[String]) -> Filed<'_> {
    Filed { same_toolpaths, ..Filed::default() }
}

/// A rough is posted, run, and the rest programmed: the rest is a try for the same revision, also when
/// the rough went out as the setup's own program, and a whole setup posted beside its parts says
/// nothing of them. Any other program or try in the folder counts as before.
#[test]
fn a_part_of_a_setup_is_tried_for_the_revision_of_a_program_not_proven_yet() {
    let own = own("P1_OP50");
    let there = files(&["P1_OP50.nc", "P1_OP50R1.nc"]);
    let (program, rough) = (&there[..1], &there[1..]);
    let rest = PostAs::Try { letter: 'T', number: None };
    let post = |post_as, filed| name_post(post_as, &own, &there, &[], None, filed).expect("a name");
    let named = post(rest, Filed { unproven: program, parts: rough, ..Filed::default() });
    assert_eq!((named.name.to_string().as_str(), named.archive.len(), named.notes.len()), ("P1_OP50T1", 0, 0));
    assert_eq!(post(rest, Filed::default()).name.to_string(), "P1_OP50BT1", "proven, or another job's");
    assert_eq!(post(PostAs::Program, Filed { parts: rough, ..Filed::default() }).alerts, Vec::<String>::new());
    assert_eq!(post(PostAs::Program, Filed::default()).alerts.len(), 1, "a try that nothing says is a part");
    let proven = post(PostAs::Proven, Filed { parts: rough, ..Filed::default() });
    assert_eq!((proven.name.to_string().as_str(), proven.archive.as_slice()), ("P1_OP50", rough));
}

/// Tries that went straight to a machine's folder are not with the part: their numbers and revision
/// count all the same, and none of them goes to the archive.
#[test]
fn tries_in_a_machines_folder_count_and_are_left_there() {
    let (own, at_machine) = (own("P1_OP50"), files(&["P1_OP50R2.nc"]));
    let post = |post_as, there: &[&str], at_machine| {
        name_post(post_as, &own, &files(there), &[], None, Filed { at_machine, ..Filed::default() }).expect("a name")
    };
    let next = post(rough(), &[], &at_machine);
    assert_eq!((next.name.to_string().as_str(), next.archive.len()), ("P1_OP50R3", 0));
    let finish = PostAs::Try { letter: 'F', number: None };
    assert_eq!(post(finish, &[], &at_machine).name.to_string(), "P1_OP50F1");
    // B was tried at the machine: it is B that is proven, and A beside it that goes to the archive.
    let tried = files(&["P1_OP50BR1.nc"]);
    assert_eq!(post(rough(), &["P1_OP50.nc"], &tried).name.to_string(), "P1_OP50BR2");
    let proven = post(PostAs::Proven, &["P1_OP50.nc"], &tried);
    assert_eq!((proven.name.to_string().as_str(), proven.archive, proven.notes.len()), ("P1_OP50B", files(&["P1_OP50.nc"]), 0));
}

#[test]
fn a_program_is_tried_proven_and_revised() {
    let first = post(rough(), &[], &[]);
    assert_eq!(first.name.to_string(), "123456-5007-0010_OP50-1AR1");
    assert!(first.archive.is_empty());

    let second = post(rough(), &["123456-5007-0010_OP50-1AR1.nc"], &[]);
    assert_eq!(second.name.to_string(), "123456-5007-0010_OP50-1AR2");
    assert_eq!(second.archive, ["123456-5007-0010_OP50-1AR1.nc"], "only the try to run stays in the folder");

    // The archived first try still counts, and a finish try has a count of its own.
    let archived = ["OP50 123456-5007-0010_OP50-1AR1 (replaced 2026-12-23 0930).nc"];
    let there = ["123456-5007-0010_OP50-1AR2.nc"];
    assert_eq!(post(rough(), &there, &archived).name.try_mark, Some(('R', 3)));
    let finish = post(PostAs::Try { letter: 'f', number: None }, &there, &archived);
    assert_eq!((finish.name.try_mark, finish.archive.len()), (Some(('F', 1)), 0), "the rough try stays beside it");
    // Even with the folder empty, a number in the archive is not used again.
    assert_eq!(post(rough(), &[], &["OP50 123456-5007-0010_OP50-1AR4 (replaced 2026-12-23 0930) (2).nc"]).name.try_mark, Some(('R', 5)));

    let there = ["123456-5007-0010_OP50-1AR2.nc", "123456-5007-0010_OP50-1AF1.nc"];
    let proven = post(PostAs::Proven, &there, &[]);
    assert_eq!(proven.name.to_string(), "123456-5007-0010_OP50-1A");
    assert_eq!((proven.tries.len(), proven.archive.len()), (2, 2));

    // With A proven, the next try is for B, and proving it puts A in the archive too.
    let b = post(rough(), &["123456-5007-0010_OP50-1A.nc"], &archived);
    assert_eq!(b.name.to_string(), "123456-5007-0010_OP50-1BR1");
    assert!(b.archive.is_empty(), "the proven program stays until B is proven");
    let b = post(PostAs::Proven, &["123456-5007-0010_OP50-1A.nc", "123456-5007-0010_OP50-1BR1.nc"], &[]);
    assert_eq!(b.name.to_string(), "123456-5007-0010_OP50-1B");
    assert_eq!(b.archive, ["123456-5007-0010_OP50-1BR1.nc", "123456-5007-0010_OP50-1A.nc"]);
    // The setup still says A: the newest one in the folder counts.
    assert_eq!(post(PostAs::Program, &["123456-5007-0010_OP50-1B.nc"], &[]).name.rev, "B");
    assert_eq!(post(PostAs::NextRevision, &["123456-5007-0010_OP50-1B.nc"], &[]).name.rev, "C");
    assert_eq!(post(PostAs::NextRevision, &[], &[]).name.rev, "A");
}

#[test]
fn other_programs_are_never_counted_or_moved() {
    let there = [
        "123456-5007-0010_OP50-2AR7.nc",
        "123456-5007-0010_OP60-1AR7.nc",
        "123456-5007-0011_OP50-1AR7.nc",
        "123456-5007-0010-FX50_OP50-1AR7.nc",
        "123456-5007-0010_OP50-1AR7.txt",
        "notes.nc",
    ];
    let named = post(rough(), &there, &[]);
    assert_eq!((named.name.try_mark, named.archive.len()), (Some(('R', 1)), 0));
    assert!(post(PostAs::Proven, &there, &[]).archive.is_empty());
}

#[test]
fn a_hand_loaded_tools_program_goes_with_its_try() {
    let there = ["123456-5007-0010_OP50-1AR1.nc", "123456-5007-0010_OP50-1AR1 O5002.nc"];
    assert_eq!(post(PostAs::Proven, &there, &[]).archive.len(), 2);
}

/// Verify Vera on #719: a further program's part name is cut two characters shorter on the Mazak.
#[test]
fn a_hand_loaded_tools_program_is_found_under_its_short_name() {
    for short_part in [None, Some("11D6"), Some("11D6A"), Some("11D6AB"), Some("11D6ABCD")] {
        let control = Control { short_part, ..MAZAK };
        let (me, tried) = (own("123456-5007-0010_OP50-1A"), own("123456-5007-0010_OP50-1AR1"));
        let named = [None, Some(2), Some(3)].map(|n| format!("{}.eia", control_name(&tried, control, n)));
        let there = [&named[..], &["8-0010_OP50-1AR1.eia".into()]].concat();
        let next = name_post(rough(), &me, &there, &[], Some(control), its_own(&there)).expect("a name");
        assert_eq!((next.name.try_mark, &next.archive[..]), (Some(('R', 2)), &named[..]));
        let proven = name_post(PostAs::Proven, &me, &there, &[], Some(control), its_own(&there)).expect("a name");
        assert_eq!(proven.archive, named);
        assert_eq!(proven.tries.iter().map(|t| t.piece).collect::<Vec<_>>(), [None, Some(2), Some(3)]);
    }
}

#[test]
fn a_program_filed_as_proven_while_another_is_tried_is_said_in_red() {
    let there = ["123456-5007-0010_OP50-1A.nc", "123456-5007-0010_OP50-1BR1.nc"];
    for post_as in [PostAs::Program, PostAs::NextRevision] {
        let named = post(post_as, &there, &[]);
        assert!(named.alerts.len() == 1 && named.alerts[0].contains("tries for revision B"), "{named:?}");
    }
    assert!(post(PostAs::Proven, &there, &[]).alerts.is_empty() && post(rough(), &there, &[]).alerts.is_empty());
    assert!(post(PostAs::Program, &there[..1], &[]).alerts.is_empty());
}

#[test]
fn a_try_typed_in_the_setups_name_is_posted_as_typed() {
    let named = name_post(PostAs::Program, &own("P1_OP50-1AR3"), &files(&["P1_OP50-1A.nc"]), &[], None, Filed::default()).expect("a name");
    assert_eq!(named.name.to_string(), "P1_OP50-1AR3");
    // Proven drops it.
    let named = name_post(PostAs::Proven, &own("P1_OP50-1AR3"), &files(&["P1_OP50-1AR3.nc"]), &[], None, Filed::default()).expect("a name");
    assert_eq!((named.name.to_string().as_str(), named.archive.len()), ("P1_OP50-1A", 1));
}

#[test]
fn a_typed_number_is_kept_and_a_wrong_letter_or_zero_is_refused() {
    let me = own("P1_OP50-1A");
    let at = |letter, number| name_post(PostAs::Try { letter, number }, &me, &[], &[], None, Filed::default());
    assert_eq!(at('S', Some(6)).expect("a name").name.to_string(), "P1_OP50-1AS6");
    assert!(at('S', Some(0)).is_err());
    assert!(at('X', None).is_err());
}

#[test]
fn revisions_skip_t_and_go_on_after_z() {
    let after: Vec<Option<String>> = ["", "A", "S", "Z", "AS", "AZ", "SZ", "ZZ"].iter().map(|r| next_revision(r)).collect();
    let want = [Some("A"), Some("B"), Some("U"), Some("AA"), Some("AU"), Some("BA"), Some("UA"), None];
    assert_eq!(after, want.map(|w| w.map(str::to_string)));
}

#[test]
fn a_mazak_name_fits_its_sixteen_characters() {
    let short = |n: &str| control_name(&own(n), MAZAK, None);
    // One that fits is the standard's own, as the shop's saved Mazak programs are.
    assert_eq!(short("11D6_OP50-1B"), "11D6_OP50-1B");
    assert_eq!(short("123456-5007-0010_OP50-1AR1"), "7-0010_OP50-1AR1");
    assert_eq!(short("123456-5007-0010_OP50-1A"), "P07-0010_OP50-1A");
    assert_eq!(short("00STD-4800-0004_OP110-1AR12"), "P004_OP110-1AR12");
    assert_eq!(control_name(&own("123456-5007-0010_OP50-1AR1"), MAZAK, Some(2)), "P010_OP50-1AR1.2");
    assert_eq!(short("A/B C_OP50-1A"), "A-B-C_OP50-1A");
    for part in ["123456-5007-0010", "0.0.0.0.0.0.0.0", "1234-501.a", "----------------", "é é é é é é é é é"] {
        for ending in ["OP50-1A", "OP50-1AR1", "OP110-12BR12"] {
            let n = short(&format!("{part}_{ending}"));
            assert!(n.len() <= MAZAK_NAME_LEN && !n.starts_with(['0', '.']), "{n}");
            assert!(n.ends_with(ending), "{n}");
        }
    }
    assert_eq!(control_stem("OP50 ACME-1234 26-1177", 16), "OP50-ACME-1234-2");
}

#[test]
fn tries_are_found_under_their_short_names() {
    let me = own("123456-5007-0010_OP50-1A");
    let there = files(&["7-0010_OP50-1AR1.eia", "8-0010_OP50-1AR5.eia"]);
    let archived = files(&["OP50 7-0010_OP50-1AR2 (replaced 2026-12-23 0930).eia"]);
    let named = name_post(rough(), &me, &there, &archived, Some(MAZAK), its_own(&there)).expect("a name");
    assert_eq!(named.name.try_mark, Some(('R', 3)));
    assert_eq!(named.archive, ["7-0010_OP50-1AR1.eia"]);
}

#[test]
fn a_typed_short_part_name_is_used_and_earlier_tries_are_still_found() {
    let typed = Control { short_part: Some("11D6"), ..MAZAK };
    assert_eq!(control_name(&own("123456-5007-0010_OP50-1B"), typed, None), "11D6_OP50-1B");
    assert_eq!(control_name(&own("P1_OP50-1B"), typed, None), "11D6_OP50-1B", "typed: used even when the whole name fits");
    let long = Control { short_part: Some("Bear plate"), ..MAZAK };
    assert_eq!(control_name(&own("123456-5007-0010_OP50-1AR1"), long, None), "Bear-p_OP50-1AR1");
    // A lettered op's letter stays after it, and the typed name is cut to make room.
    let lettered = |short_part| Control { short_part: Some(short_part), letter: Some("A"), ..MAZAK };
    assert_eq!(control_name(&own("123456.a_OP50-1B"), lettered("11D6"), None), "11D6.a_OP50-1B");
    assert_eq!(control_name(&own("123456.a_OP50-1AR1"), lettered("Bear plate"), None), "Bear.a_OP50-1AR1");
    // Tries posted before and after the short name was typed count together.
    let there = files(&["11D6_OP50-1AR2.eia"]);
    let archived = files(&["OP50 7-0010_OP50-1AR1 (replaced 2026-12-23 0930).eia"]);
    let named = name_post(rough(), &own("123456-5007-0010_OP50-1A"), &there, &archived, Some(typed), its_own(&there)).expect("a name");
    assert_eq!((named.name.try_mark, named.archive.len()), (Some(('R', 3)), 1));
}

#[test]
fn a_proven_program_is_compared_with_its_try_but_for_the_name() {
    let tried = "O05001 (P1_OP50-1AR2)\r\nG1 X1.\r\n";
    assert!(same_but_name((tried, "P1_OP50-1AR2"), ("O05001 (P1_OP50-1A)\nG1 X1.\n", "P1_OP50-1A")));
    assert!(!same_but_name((tried, "P1_OP50-1AR2"), ("O05001 (P1_OP50-1A)\nG1 X2.\n", "P1_OP50-1A")));
    assert!(same_but_name((tried, "P1_OP50-1AR2"), ("O05001 (P1_OP50-1A)\n\n(NOTE: CHECK THE JAW)\nG1 X1.\n", "P1_OP50-1A")));
}

/// George, 2026-12-27: "the 1 and the A are implied if they are not there".
#[test]
fn a_name_without_its_stage_and_revision_is_the_same_program() {
    let short = |post_as, folder: &[&str]| {
        let me = ProgramName { spelled: Spelled::default(), ..own("P1_OP50-1A") };
        name_post(post_as, &me, &files(folder), &[], None, its_own(&files(folder))).expect("a name")
    };
    let named = |n: &Named| (n.name.to_string(), n.archive.clone());
    assert_eq!(named(&short(PostAs::Program, &[])), ("P1_OP50".into(), vec![]));
    assert_eq!(named(&short(rough(), &[])), ("P1_OP50R1".into(), vec![]));
    // A file keeps its name, and is found under either.
    assert_eq!(named(&short(PostAs::Program, &["P1_OP50-1A.nc"])), ("P1_OP50-1A".into(), vec![]));
    assert_eq!(named(&short(PostAs::Program, &["P1_OP50.nc", "P1_OP50-1A.nc"])), ("P1_OP50".into(), files(&["P1_OP50-1A.nc"])));
    assert_eq!(named(&short(rough(), &["P1_OP50-1AR1.nc"])), ("P1_OP50R2".into(), files(&["P1_OP50-1AR1.nc"])));
    assert_eq!(named(&short(PostAs::Proven, &["P1_OP50-1AR1.nc", "P1_OP50F1.nc"])).0, "P1_OP50");
    assert_eq!(named(&short(rough(), &["P1_OP50-1A.nc"])).0, "P1_OP50BR1", "A is proven, so this is for B");
    assert_eq!(named(&short(PostAs::NextRevision, &["P1_OP50.nc"])), ("P1_OP50B".into(), files(&["P1_OP50.nc"])));
    // A part 2 and the probe program are others.
    assert_eq!(named(&short(rough(), &["P1_OP50-2R4.nc", "P1_OP50-0.nc"])), ("P1_OP50R1".into(), vec![]));
}

/// George, 2026-12-27: a rough is posted and run while the rest is programmed.
#[test]
fn a_try_of_other_toolpaths_stays_in_the_folder() {
    let there = ["123456-5007-0010_OP50-1AF1.nc", "123456-5007-0010_OP50-1AF2.nc"];
    let finish = PostAs::Try { letter: 'F', number: None };
    let next = repost(finish, &there, &[], &there[1..]);
    assert_eq!((next.name.try_mark, &next.archive[..]), (Some(('F', 3)), &files(&there[1..])[..]));
    assert!(repost(finish, &there, &[], &[]).archive.is_empty());
}

#[test]
fn a_further_programs_mark_never_reads_as_the_op() {
    let me = ProgramName { spelled: Spelled::default(), ..own("11D6_OP50-1A") };
    assert_eq!(control_name(&me, MAZAK, None), "11D6_OP50");
    let second = control_name(&me, MAZAK, Some(2));
    assert_eq!(second, "11D6_OP50-1.2");
    let tried = ProgramName { try_mark: Some(('R', 1)), ..me.clone() };
    let there = [tried.clone(), me].map(|n| format!("{}.eia", control_name(&n, MAZAK, Some(2))));
    let found: Vec<_> = there.iter().filter_map(|f| same_program(f, &tried, Some(MAZAK))).map(|t| (t.piece, t.name.try_mark)).collect();
    assert_eq!(found, [(Some(2), Some(('R', 1))), (Some(2), None)]);
}
