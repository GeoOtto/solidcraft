use super::*;

const JOBS: &str = r"K:\Jobs";

#[test]
fn a_design_in_the_customers_folder_names_its_customer_and_part() {
    let p = part_place(r"k:\jobs\ACME_Inc\TP-1000\CAM_Data\TP-1000.sc", JOBS).expect("in the folder");
    assert_eq!((p.customer.as_str(), p.part.as_str(), p.folder.as_str()), ("ACME_Inc", "TP-1000", r"k:\jobs\ACME_Inc\TP-1000"));
    for elsewhere in [r"K:\Jobs\ACME_Inc\TP-1000.sc", r"C:\Jobs\ACME_Inc\TP-1000\x.sc", r"K:\Jobs\..\TP-1000\x.sc", "TP-1000.sc"] {
        assert_eq!(part_place(elsewhere, JOBS), None, "{elsewhere}");
    }
}

#[test]
fn the_part_is_the_jobs_else_the_folders_else_the_files() {
    let part = |job: &JobContext, design: Option<&str>| part_name(job, design, JOBS);
    let mut job = JobContext::default();
    assert_eq!(part(&job, None), None);
    assert_eq!(part(&job, Some(r"K:\Jobs\ACME\TP-1000\CAM_Data\new try.sc")).as_deref(), Some("TP-1000"));
    for (file, is) in
        [("TP-1000.sc", "TP-1000"), ("TP-1000_REVB.sc", "TP-1000"), ("TP-1000_3D_Model_Rev_B.step", "TP-1000"), ("bracket.sc", "bracket")]
    {
        let path = format!("/home/me/{file}");
        assert_eq!(part(&job, Some(&path)).as_deref(), Some(is));
    }
    job.part_number = Some("P-7".into());
    assert_eq!(part(&job, Some(r"K:\Jobs\ACME\TP-1000\x.sc")).as_deref(), Some("P-7"));
}

#[test]
fn a_work_orders_page_stays_on_the_shops_own_site_whatever_a_folder_is_called() {
    let place = |customer: &str, part: &str| PartPlace { customer: customer.into(), part: part.into(), folder: String::new(), sep: '\\' };
    assert_eq!(
        work_order_page("https://proshop.example.com/", &place("ACME_Inc", "TP 1000/@#?é")).as_deref(),
        Some("https://proshop.example.com/procnc/parts/#mmtOpenWorkOrder=ACME_Inc/TP%201000%2F%40%23%3F%C3%A9")
    );
    for bad in ["", "http://proshop.example.com", "https://", "https://a@b.example", "https://a.example/x", "https://a b", "proshop.example.com"] {
        assert_eq!(work_order_page(bad, &place("A", "B")), None, "{bad}");
    }
}
