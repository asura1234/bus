use super::*;

#[test]
fn extracts_top_bus_frames_from_macos_sample_dump() {
    let dump = "\
Call graph:
    1897 Thread_12345   DispatchQueue_1: com.apple.main-thread  (serial)
    + 1897 start  (in dyld) + 6076
    +   1691 bus::client::rooms::ui::BusUi::receive_snapshot::h0123456789abcdef  (in bus) + 412  [0x1001]
    +     1400 bus::messaging::model::developer_notifications::developer_alerts  (in bus) + 88  [0x1002]
    +     291 bus::client::rooms::ring::ringing_room  (in bus) + 44  [0x1003]
    +   200 bus::client::compositor::compose::ClientShellState::compose  (in bus) + 12  [0x1004]
";
    let top = extract_top_bus_frames(dump, 3);
    assert_eq!(top.len(), 3);
    assert_eq!(
        top[0],
        (
            "bus::client::rooms::ui::BusUi::receive_snapshot".into(),
            1691
        )
    );
    assert_eq!(
        top[1],
        (
            "bus::messaging::model::developer_notifications::developer_alerts".into(),
            1400
        )
    );
    assert_eq!(
        top[2],
        ("bus::client::rooms::ring::ringing_room".into(), 291)
    );
}

#[test]
fn read_stall_top_frames_rejects_path_traversal() {
    let dir = crate::utils::test_temp::unique_temp_path("perf-stall-frames");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("stall-1.txt"),
        "  + 42 bus::client::perf::sample  (in bus) + 1\n",
    )
    .unwrap();
    assert_eq!(
        read_stall_top_frames(&dir, "stall-1.txt", 5),
        vec![("bus::client::perf::sample".into(), 42)]
    );
    assert!(read_stall_top_frames(&dir, "../stall-1.txt", 5).is_empty());
    assert!(read_stall_top_frames(&dir, "sub/stall-1.txt", 5).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}
