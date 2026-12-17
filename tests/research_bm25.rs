use hurairah::research::bm25::{self, Index};

#[test]
fn words_are_cut_and_common_ones_dropped() {
    assert_eq!(bm25::words("How do Lifetimes work in Rust's borrow-checker?"), vec!["lifetime", "work", "rust", "borrow", "checker"]);
    // "class" keeps its s, short words and lone letters go
    assert_eq!(bm25::words("a class x of is"), vec!["class"]);
    assert_eq!(bm25::words("ما هو البرنامج"), vec!["البرنامج"]);
}

#[test]
fn query_keeps_the_highest_weight() {
    let q = bm25::query(&[("rust lifetimes", 1.0), ("lifetime errors", 2.0)]);
    assert_eq!(q, vec![("error".to_string(), 2.0), ("lifetime".to_string(), 2.0), ("rust".to_string(), 1.0)]);
}

#[test]
fn the_matching_part_wins() {
    let parts = [
        "Installing Rust with rustup on Linux and macOS.",
        "Lifetimes tell the compiler how long references are valid. A lifetime annotation looks like 'a.",
        "Cargo builds the project and fetches its dependencies.",
        "Closures can capture values from their environment.",
    ];
    let idx = Index::new(&parts);
    assert_eq!(idx.len(), 4);
    let s = idx.scores(&bm25::query(&[("how do lifetimes work for references", 1.0)]));
    let best = bm25::best(&s, &[false; 4], 2);
    assert_eq!(best, vec![1]); // the others share no word with the question
    assert!(s[0] == 0.0 && s[2] == 0.0);
    // a part already read is not offered again
    assert!(bm25::best(&s, &[false, true, false, false], 2).is_empty());
}

#[test]
fn rare_words_count_more_and_weak_parts_are_cut() {
    let parts = ["rust rust rust error", "rust borrow", "rust", "rust tokio"];
    let idx = Index::new(&parts);
    let s = idx.scores(&bm25::query(&[("rust borrow error", 1.0)]));
    // "rust" is in every part, so it adds little; "borrow" and "error" decide
    assert!(s[1] > s[2] * 4.0 && s[0] > s[2] * 4.0);
    let b = bm25::best(&s, &[false; 4], 4);
    assert_eq!(b.len(), 2, "{:?}", s); // parts with only "rust" are under a quarter of the best
    assert!(b.contains(&0) && b.contains(&1));
}
