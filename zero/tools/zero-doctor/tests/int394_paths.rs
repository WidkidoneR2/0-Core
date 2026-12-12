#[test]
fn int394_f0209_no_test_or_example_names_a_home_path() {
    let home = concat!("/home/", "christian");
    let src = include_str!("../src/run.rs");
    let example = include_str!("../examples/run.rs");
    assert!(!src.contains(home), "src/run.rs names a home path");
    assert!(!example.contains(home), "examples/run.rs names a home path");
}
