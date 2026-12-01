use zengine_basisu::Ktx2;

#[test]
fn garbage_is_refused() {
    assert!(Ktx2::open(b"not a ktx2 file at all").is_none());
    assert!(Ktx2::open(&[]).is_none());
}
