use usagi_pkg::str_crc;

#[test]
fn the_checksum_is_the_engines() {
    // `appStrCrc` in a Unicode build: both bytes of each UTF-16 unit.
    assert_eq!(str_crc(""), 0);
    assert_eq!(str_crc("abc"), 4068749146);
    assert_eq!(str_crc("é€"), 1962996005);
}
