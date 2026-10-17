use zengine_core::{Guid, LogLevel, base64, files, log};

#[test]
fn guid_round_trip() {
    let g = Guid::generate();
    assert!(!g.is_null());
    let s = g.to_string();
    assert_eq!(s.len(), 32);
    assert_eq!(Guid::parse(&s), g);
    assert_eq!(Guid::parse(&s.to_uppercase()), g);
    assert!(Guid::parse("xyz").is_null());
    assert!(Guid::parse("0123456789abcdef0123456789abcdeg").is_null());
    let json = serde_json::to_string(&g).unwrap();
    assert_eq!(serde_json::from_str::<Guid>(&json).unwrap(), g);
}

#[test]
fn base64_matches_rfc4648() {
    for (raw, enc) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
        assert_eq!(base64::encode(raw.as_bytes()), enc);
        assert_eq!(base64::decode(enc), raw.as_bytes());
    }
    assert_eq!(base64::decode("Zm9v\nYmFy"), b"foobar");
}

#[test]
fn text_files_are_atomic_and_strip_bom() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("a/b/c.txt");
    files::write_text_file(&p, "\u{feff}hello").unwrap();
    assert_eq!(files::read_text_file(&p).unwrap(), "hello");
    files::write_text_file(&p, "again").unwrap();
    assert_eq!(files::read_text_file(&p).unwrap(), "again");
    assert!(!dir.path().join("a/b/c.txt.tmp").exists());
    assert_eq!(files::str_icmp("Assets", "assets"), std::cmp::Ordering::Equal);
}

// All log assertions live in one test: the log is process-global.
#[test]
fn log_ring_buffer_and_sync() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("logs/editor.log");
    log::set_file(Some(&file)).unwrap();
    log::clear();

    let mut mirror = Vec::new();
    let mut ver = log::NO_VERSION;
    zengine_core::log_info!("hello {}", 1);
    log::warn("careful");
    assert_eq!(log::sync(&mut mirror, &mut ver), log::SyncResult::Replaced);
    assert_eq!(mirror.len(), 2);

    let errors_before = log::error_count();
    zengine_core::log_error!("boom");
    assert_eq!(log::sync(&mut mirror, &mut ver), log::SyncResult::Dropped(0));
    assert_eq!(mirror.len(), 3);
    assert_eq!(log::error_count(), errors_before + 1);
    assert_eq!(log::count_by_level(), log::Counts { info: 1, warnings: 1, errors: 1 });
    assert_eq!(log::last().unwrap().level, LogLevel::Error);

    // Overflow the ring buffer: the mirror drops what fell off the front.
    for i in 0..5000 {
        log::info(format!("spam {i}"));
    }
    assert_eq!(log::sync(&mut mirror, &mut ver), log::SyncResult::Dropped(3));
    assert_eq!(mirror.len(), 5000);
    log::info("one more");
    assert_eq!(log::sync(&mut mirror, &mut ver), log::SyncResult::Dropped(1));
    assert_eq!(mirror, log::snapshot());

    log::clear();
    assert_eq!(log::sync(&mut mirror, &mut ver), log::SyncResult::Replaced);
    assert!(mirror.is_empty());

    log::flush();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("[info] hello 1\n") && text.contains("[error] boom\n"));
    log::set_file(None).unwrap();
}
