use super::*;

/// One of the shop's machines, as a setup on it puts it in the job.
pub(crate) fn machine(id: &str) -> Machine {
    let mut s = solidcraft_engine::Session::default();
    s.execute("solid.box", &json!({"length": 40, "width": 30, "height": 20})).unwrap();
    s.execute("cam.setup.create", &json!({"machine": id})).unwrap();
    s.doc.manufacture.machines.iter().find(|m| m.id == id).cloned().unwrap()
}

/// The shop's own library names: each goes with its machine, the tools in it first.
#[test]
fn a_library_goes_with_the_machine_its_name_says() {
    let umc = machine("haas-umc-500");
    let ranks = ["500 - In Machine - 500", "500", "500 - Out Machine - 500", "750 - In Machine-750", "_VF2ss", "Library", "M Tools"]
        .map(|l| rank(l, Some(&umc)));
    assert_eq!(ranks, [0, 1, 2, OTHER, OTHER, OTHER, OTHER]);
    let of = |id: &str, library: &str| rank(library, Some(&machine(id))) != OTHER;
    assert!(of("haas-vf-2ss", "_VF2ss") && !of("haas-vf-2ss", "VF9"));
    assert!(of("haas-vm-3-2017", "VM3-A") && !of("haas-vm-3-2017", "VM6"));
    assert!(of("mazak-vc-ez-16x", "EZ16X - Out Machine -16X"));
    assert!(of("haas-smm2", "Super Mini Mill 2 - Shear Hangers"));
    assert_eq!(rank("500", None), OTHER, "no machine yet: every library alike");
    let named = Machine { tool_library: Some("Library".into()), ..umc };
    assert_eq!(rank("Library", Some(&named)), 0, "the library a machine names itself comes first");
}
