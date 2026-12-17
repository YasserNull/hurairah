use hurairah::research::clean::{self, Cleaner};
use hurairah::research::doc::{Doc, Place};

#[test]
fn what_may_go() {
    assert!(clean::may_drop("Back to top"));
    assert!(clean::may_drop("Chapter 3 · 45"));
    assert!(!clean::may_drop("}"));
    assert!(!clean::may_drop("    return x;"));
    assert!(!clean::may_drop("| a | b |"));
    assert!(!clean::may_drop("# Install"));
    assert!(!clean::may_drop(&"long prose ".repeat(10)));
}

#[test]
fn repeated_lines_in_one_text() {
    let text = "Intro text here.\nCopy\nfn a() {}\nCopy\n}\n}\n}\nCopy\nEnd of it.\n";
    let mut c = Cleaner::default();
    let (out, kept, dropped) = c.clean("", text);
    assert_eq!(dropped, 3);
    // code lines repeat for good reason and stay
    assert_eq!(out, "Intro text here.\nfn a() {}\n}\n}\n}\nEnd of it.\n");
    // offsets follow the cut: "End" moved up by three "Copy\n" lines
    let end = text.find("End").unwrap();
    assert_eq!(kept.map(end), out.find("End").unwrap());
    // an offset inside a dropped line moves to the next line kept
    assert_eq!(kept.map(text.find("Copy").unwrap()), out.find("fn a").unwrap());
}

#[test]
fn page_numbers_count_as_the_same_line() {
    let text = "Rust in Action 12\nOwnership moves values.\nRust in Action 13\nBorrowing lends them.\nRust in Action 14\n";
    let (out, _, dropped) = Cleaner::default().clean("", text);
    assert_eq!(dropped, 3);
    assert_eq!(out, "Ownership moves values.\nBorrowing lends them.\n");
}

#[test]
fn what_a_site_shows_on_every_page() {
    let mut c = Cleaner::default();
    let page = |body: &str| format!("Docs home\nSign in to edit\n{}\n", body);
    // the first two pages teach the cleaner; from the third on the lines go
    assert_eq!(c.clean("doc.example", &page("Page one says this.")).2, 0);
    assert_eq!(c.clean("doc.example", &page("Page two says that.")).2, 0);
    let (out, _, dropped) = c.clean("doc.example", &page("Page three is new."));
    assert_eq!(dropped, 2);
    assert_eq!(out, "Page three is new.\n");
    // another site has its own memory
    assert_eq!(c.clean("other.example", &page("Elsewhere.")).2, 0);
}

#[test]
fn a_doc_keeps_its_places_and_links_right() {
    let text = "Skip to content\n# A\nalpha\nSkip to content\n# B\nbeta\nSkip to content\n";
    let d = Doc { title: "t".into(), text: text.into(), places: vec![Place { at: text.find("# A").unwrap(), label: "A".into() }, Place { at: text.find("# B").unwrap(), label: "B".into() }], paged: false };
    let links = vec![("https://x/b".to_string(), Some(text.find("beta").unwrap())), ("https://x/menu".to_string(), None)];
    let (d2, l2, dropped) = Cleaner::default().doc("", &d, &links);
    assert_eq!(dropped, 3);
    assert_eq!(d2.text, "# A\nalpha\n# B\nbeta\n");
    assert_eq!(&d2.text[d2.places[1].at..d2.places[1].at + 3], "# B");
    assert_eq!(&d2.text[l2[0].1.unwrap()..l2[0].1.unwrap() + 4], "beta");
    assert_eq!(l2[1].1, None);
}

#[test]
fn copies_of_a_page_are_spotted() {
    let a = "Ownership is a set of rules that govern how a Rust program manages memory. ".repeat(3)
        + "All programs have to manage the way they use a computer's memory while running. Some languages have garbage collection.";
    let copy = format!("Mirror of the Rust book. {} Last edited today.", a);
    let other = "Borrowing lets code use a value without taking ownership of it, through references that never outlive the value they point to, checked when compiling.".to_string();
    let (sa, sc, so) = (clean::sketch(&a), clean::sketch(&copy), clean::sketch(&other));
    assert!(clean::similar(&sa, &sc) >= 0.8, "{}", clean::similar(&sa, &sc));
    assert!(clean::similar(&sa, &so) < 0.2);
    // too short to say anything
    assert!(clean::sketch("a few words only").is_empty());
    assert_eq!(clean::similar(&[], &sa), 0.0);
}
