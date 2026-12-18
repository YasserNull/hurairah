use hurairah::term::{Decoder, Key};

fn keys(bytes: &[u8]) -> Vec<Key> {
    let mut d = Decoder::default();
    bytes.iter().flat_map(|&b| d.push(b)).collect()
}

#[test]
fn ascii_and_controls() {
    assert_eq!(keys(b"a\r\n\t\x7f\x08\x03\x04\x15\x17\x01"), vec![
        Key::Char('a'), Key::Cr, Key::Lf, Key::Tab, Key::Backspace, Key::Backspace,
        Key::CtrlC, Key::CtrlD, Key::CtrlU, Key::CtrlW, Key::Other,
    ]);
}

#[test]
fn utf8() {
    assert_eq!(keys("هر😀".as_bytes()), vec![Key::Char('ه'), Key::Char('ر'), Key::Char('😀')]);
    // a broken sequence does not eat the next character
    assert_eq!(keys(b"\xd9a"), vec![Key::Other, Key::Char('a')]);
}

#[test]
fn escapes() {
    assert_eq!(keys(b"\x1b[A\x1b[B\x1bOA\x1b[200~x\x1b[201~\x1b[1;5C"), vec![
        Key::Up, Key::Down, Key::Up, Key::PasteStart, Key::Char('x'), Key::PasteEnd, Key::Other,
    ]);
    assert_eq!(keys(b"\x1bz"), vec![Key::Esc, Key::Char('z')]);
    assert_eq!(keys(b"\x1b\x1b[A"), vec![Key::Esc, Key::Up]);
}

#[test]
fn left_and_right() {
    assert_eq!(keys(b"\x1b[D\x1b[C\x1bOD\x1bOC"), vec![Key::Left, Key::Right, Key::Left, Key::Right]);
}
