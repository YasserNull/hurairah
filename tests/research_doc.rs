use hurairah::research::doc::{self, Kind, Place};
use hurairah::research::proc;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::AtomicBool;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hurairah-doc-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn kinds() {
    assert_eq!(doc::kind(b"%PDF-1.7 ...", "application/octet-stream", "https://x/a"), Kind::Pdf);
    let mut epub = b"PK\x03\x04".to_vec();
    epub.resize(30, 0);
    epub.extend_from_slice(b"mimetypeapplication/epub+zipxx");
    assert_eq!(doc::kind(&epub, "", "https://x/book"), Kind::Epub);
    assert_eq!(doc::kind(b"PK\x03\x04rest", "application/zip", "https://x/a.zip"), Kind::Zip);
    assert_eq!(doc::kind(b"PK\x03\x04rest", "", "https://x/b.epub?dl=1"), Kind::Epub);
    assert_eq!(doc::kind(&[0x1f, 0x8b, 8], "application/gzip", "https://x/a.tar.gz"), Kind::Tar("z"));
    assert_eq!(doc::kind(&[0x1f, 0x8b, 8], "", "https://x/log.gz"), Kind::Other);
    assert_eq!(doc::kind(b"<!DOCTYPE html><p>x", "", "https://x/"), Kind::Html);
    assert_eq!(doc::kind(b"<p>x</p>", "text/html", "https://x/"), Kind::Html);
    assert_eq!(doc::kind(b"# README\nhi", "text/plain", "https://x/README.md"), Kind::Text);
    assert_eq!(doc::kind(b"{\"a\":1}", "application/json", "https://x/"), Kind::Text);
    assert_eq!(doc::kind(b"\x89PNG\r\n\x1a\n\0\0", "image/png", "https://x/a.png"), Kind::Other);
}

#[test]
fn markdown_places() {
    let d = doc::from_text("# Title\nintro\n```\n# not a heading\n```\n## Install\nrun\n#tag\n", "README.md");
    assert_eq!(d.title, "Title");
    assert_eq!(d.places, vec![Place { at: 0, label: "Title".into() }, Place { at: 38, label: "Install".into() }]);
    assert_eq!(&d.text[38..48], "## Install");
    assert_eq!(doc::from_text("plain", "notes.txt").title, "notes.txt");
}

#[test]
fn pdf_pages() {
    let d = doc::pdf_text("Ch 1\nA.\n\x0cCh 2\nB.\n\x0c");
    assert!(d.paged);
    assert_eq!(d.text, "Ch 1\nA.\nCh 2\nB.\n");
    assert_eq!(d.places, vec![Place { at: 0, label: "p.1 Ch 1".into() }, Place { at: 8, label: "p.2 Ch 2".into() }]);
    if !proc::have("pdftotext") {
        eprintln!("pdftotext not found, skipped");
        return;
    }
    let d = doc::pdf(PathBuf::from("tests/data/two-pages.pdf").as_path(), &AtomicBool::new(false)).unwrap();
    assert_eq!(d.places.len(), 2);
    assert_eq!(d.places[1].label, "p.2 Chapter 2 Borrowing");
    assert!(d.text.contains("References borrow without owning."));
    let e = doc::pdf(PathBuf::from("tests/data/missing.pdf").as_path(), &AtomicBool::new(false)).unwrap_err();
    assert!(e.contains("pdftotext"), "{}", e);
}

fn write(root: &std::path::Path, rel: &str, s: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, s).unwrap();
}

fn book(root: &std::path::Path) {
    write(root, "mimetype", "application/epub+zip");
    write(root, "META-INF/container.xml", r#"<?xml version="1.0"?><container><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#);
    write(root, "OEBPS/content.opf", r#"<package><metadata><dc:title>The &amp; Book</dc:title></metadata>
<manifest><item id="c2" href="text/ch%202.xhtml" media-type="application/xhtml+xml"/><item id="c1" href="text/ch1.xhtml"/><item id="css" href="s.css"/></manifest>
<spine><itemref idref="c1"/><itemref idref="c2"/><itemref idref="nope"/></spine></package>"#);
    write(root, "OEBPS/text/ch1.xhtml", "<html><body><h1>One</h1><p>First chapter.</p><h2>Part</h2><p>more</p></body></html>");
    write(root, "OEBPS/text/ch 2.xhtml", "<html><head><title>Two</title></head><body><p>Second chapter.</p></body></html>");
}

#[test]
fn epub_in_spine_order() {
    let root = tmp("epub");
    book(&root);
    let d = doc::epub(&root).unwrap();
    assert_eq!(d.title, "The & Book");
    let labels: Vec<&str> = d.places.iter().map(|p| p.label.as_str()).collect();
    assert_eq!(labels, vec!["One", "Part", "Two"]);
    assert!(d.text.find("First chapter").unwrap() < d.text.find("Second chapter").unwrap());
    assert_eq!(&d.text[d.places[1].at..d.places[1].at + 7], "## Part");
    assert!(doc::epub(&tmp("empty")).is_err());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn read_inside_refuses_escapes() {
    let root = tmp("inside");
    write(&root, "a/b.txt", "ok");
    assert_eq!(doc::read_inside(&root, "a/b.txt").unwrap(), b"ok");
    assert!(doc::read_inside(&root, "../x").is_none());
    assert!(doc::read_inside(&root, "/etc/passwd").is_none());
    assert!(doc::read_inside(&root, "a").is_none());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/etc/hostname", root.join("link")).unwrap();
        assert!(doc::read_inside(&root, "link").is_none());
    }
    let _ = fs::remove_dir_all(root);
}

#[test]
fn unpack_archives() {
    let src = tmp("src");
    book(&src);
    let out = tmp("out");
    let no = AtomicBool::new(false);
    if proc::have("tar") {
        let a = out.join("b.tar.gz");
        assert!(Command::new("tar").arg("-czf").arg(&a).arg("-C").arg(&src).arg(".").status().unwrap().success());
        let k = doc::kind(&fs::read(&a).unwrap()[..2], "", "x.tar.gz");
        assert_eq!(k, Kind::Tar("z"));
        assert!(doc::unpacked_size(&a, &k, &no).unwrap() > 300);
        doc::unpack(&a, &k, &out.join("t"), 1 << 20, &no).unwrap();
        assert!(doc::epub(&out.join("t")).is_ok());
        assert!(doc::unpack(&a, &k, &out.join("t2"), 10, &no).unwrap_err().contains("limit"));
    }
    if proc::have("zip") && proc::have("unzip") {
        let a = out.join("b.zip");
        assert!(Command::new("zip").arg("-qr").arg(&a).arg(".").current_dir(&src).status().unwrap().success());
        doc::unpack(&a, &Kind::Zip, &out.join("z"), 1 << 20, &no).unwrap();
        assert!(doc::epub(&out.join("z")).is_ok());
    }
    let _ = fs::remove_dir_all(src);
    let _ = fs::remove_dir_all(out);
}

#[test]
fn proc_limits() {
    let no = AtomicBool::new(false);
    let mut c = Command::new("sh");
    c.args(["-c", "yes | head -c 200000"]);
    assert_eq!(proc::run(c, std::time::Duration::from_secs(10), 1000, &no).unwrap().len(), 1000);
    let mut c = Command::new("sleep");
    c.arg("5");
    let t = std::time::Instant::now();
    assert!(proc::run(c, std::time::Duration::from_millis(200), 10, &no).unwrap_err().contains("took over"));
    assert!(t.elapsed().as_secs() < 3);
    let mut c = Command::new("sh");
    c.args(["-c", "echo bad >&2; exit 3"]);
    assert!(proc::run(c, std::time::Duration::from_secs(5), 10, &no).unwrap_err().contains("bad"));
}
