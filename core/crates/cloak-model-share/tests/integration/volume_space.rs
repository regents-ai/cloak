use cloak_model_share::runtime::available_volume_bytes;

#[test]
fn available_volume_bytes_reports_positive_space_for_existing_and_nested_paths() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let direct = available_volume_bytes(tmp.path())
        .expect("available_volume_bytes must return Some on Unix and Windows");
    assert!(direct > 0, "expected positive free space, got {direct}");

    let nested = tmp.path().join("uncreated-subdir").join("staging");
    let via_ancestor = available_volume_bytes(&nested)
        .expect("available_volume_bytes must resolve existing ancestor");
    assert!(via_ancestor > 0, "expected positive ancestor free space, got {via_ancestor}");
}
