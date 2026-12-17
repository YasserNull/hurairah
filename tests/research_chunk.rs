use hurairah::research::chunk::{self, Tokens};
use hurairah::research::doc;

#[test]
fn token_guess_and_calibration() {
    let mut t = Tokens::default();
    assert_eq!(t.count("abcdefg"), 2);
    assert_eq!(t.bytes(100), 350);
    t.calibrate(1000, 100); // too small to trust
    assert_eq!(t.bytes_per_token, 3.5);
    for _ in 0..30 {
        t.calibrate(20000, 10000); // the engine says 2 bytes a token (Arabic text, say)
    }
    assert!((t.bytes_per_token - 2.0).abs() < 0.01);
}

#[test]
fn pieces_cover_everything_with_overlap() {
    let para = "word ".repeat(30) + "\n\n";
    let text = para.repeat(40);
    let p = chunk::pieces(&text, 1000, 100);
    assert_eq!(p[0].0, 0);
    assert_eq!(p.last().unwrap().1, text.len());
    for w in p.windows(2) {
        assert!(w[1].0 < w[0].1, "pieces overlap");
        assert!(w[1].0 > w[0].0, "pieces move forward");
    }
    for &(a, b) in &p {
        assert!(b - a <= 1000);
        // cut on a paragraph break, except the last
        if b < text.len() {
            assert!(text[..b].ends_with("\n\n"), "{:?}", &text[b - 5..b]);
        }
    }
}

#[test]
fn pieces_edge_cases() {
    assert!(chunk::pieces("", 100, 10).is_empty());
    assert_eq!(chunk::pieces("short", 100, 10), vec![(0, 5)]);
    // one long line without spaces and multibyte letters: still ends, never splits a letter
    let s = "كلمة".repeat(500);
    let p = chunk::pieces(&s, 100, 10);
    assert_eq!(p.last().unwrap().1, s.len());
    for &(a, b) in &p {
        assert!(s.is_char_boundary(a) && s.is_char_boundary(b));
    }
    let s = "x".repeat(10_000);
    assert!(chunk::pieces(&s, 64, 1000).len() < 400);
}

#[test]
fn labels() {
    let d = doc::pdf_text("one\n\x0ctwo\nlines\n\x0cthree\n\x0c");
    let p3 = d.places[2].at;
    assert_eq!(chunk::label(&d, 0, 3), "p.1");
    assert_eq!(chunk::label(&d, 0, p3 + 2), "p.1-3");
    let t = doc::from_text("# A\nx\ny\n## B\nz\n", "f.md");
    assert_eq!(chunk::label(&t, 0, 4), "line 1 (A)");
    assert_eq!(chunk::label(&t, 6, t.text.len()), "lines 3-5 (A)");
    assert_eq!(chunk::label(&t, 8, t.text.len()), "lines 4-5 (B)");
    assert_eq!(chunk::line_of("a\nb\nc", 4), 3);
}
