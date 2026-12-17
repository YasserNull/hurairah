use hurairah::research::proc;
use hurairah::research::repo;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hurairah-repo-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn write(root: &Path, rel: &str, b: &[u8]) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, b).unwrap();
}

#[test]
fn addresses() {
    assert_eq!(repo::clone_url("https://github.com/rust-lang/rust").unwrap(), "https://github.com/rust-lang/rust.git");
    assert_eq!(repo::clone_url("https://github.com/a/b.git").unwrap(), "https://github.com/a/b.git");
    assert_eq!(repo::clone_url("https://www.github.com/a/b/tree/main/src?x=1").unwrap(), "https://github.com/a/b.git");
    assert_eq!(repo::clone_url("https://gitlab.com/g/p").unwrap(), "https://gitlab.com/g/p.git");
    assert!(repo::clone_url("https://github.com/rust-lang").is_none());
    assert!(repo::clone_url("https://github.com/topics/rust").is_none());
    assert!(repo::clone_url("https://github.com/a/b/stargazers").is_none());
    assert!(repo::clone_url("https://example.com/a/b").is_none());
    assert_eq!(repo::github_raw("https://github.com/a/b/blob/main/src/lib.rs").unwrap(), "https://raw.githubusercontent.com/a/b/main/src/lib.rs");
    assert!(repo::github_raw("https://github.com/a/b/tree/main/src").is_none());
}

#[test]
fn tree_map_grep_read() {
    let r = tmp("tree");
    write(&r, "README.md", b"# Demo\nuse the Frobnicate API\n");
    write(&r, "src/lib.rs", b"pub fn frobnicate() {}\n// nothing\n");
    write(&r, "src/net/tls.rs", b"fn handshake() { frobnicate(); }\n");
    write(&r, "node_modules/x/index.js", b"frobnicate");
    write(&r, ".git/config", b"frobnicate");
    write(&r, "logo.png", b"\x89PNG\0\0\0frobnicate");
    write(&r, "empty.txt", b"");
    write(&r, "big.txt", &vec![b'a'; (repo::MAX_FILE + 1) as usize]);
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc/hostname", r.join("link.txt")).unwrap();

    let f = repo::files(&r);
    let paths: Vec<&str> = f.iter().map(|x| x.path.as_str()).collect();
    assert_eq!(paths, vec!["README.md", "src/lib.rs", "src/net/tls.rs"]);

    let m = repo::map(&f);
    assert_eq!(m.text, "README.md (1 KB)\nsrc/lib.rs (1 KB)\nsrc/net/tls.rs (1 KB)\n");
    let labels: Vec<&str> = m.places.iter().map(|p| p.label.as_str()).collect();
    assert_eq!(labels, vec!["./", "src/"]);

    // files whose path holds the word come first
    let g = repo::grep(&r, &f, &["TLS".into(), "frobnicate".into()], 10);
    assert_eq!(g[0].path, "src/net/tls.rs");
    assert_eq!(g.len(), 3);
    assert_eq!(repo::grep(&r, &f, &["frobnicate".into()], 1).len(), 1);
    assert!(repo::grep(&r, &f, &["  ".into()], 10).is_empty());

    let d = repo::read(&r, "README.md").unwrap();
    assert_eq!(d.title, "README.md");
    assert_eq!(d.places[0].label, "Demo");
    assert!(repo::read(&r, "../x").is_none());
    let _ = fs::remove_dir_all(r);
}

#[test]
fn clone_local_is_refused_and_errors_are_plain() {
    let no = AtomicBool::new(false);
    let d = tmp("clone");
    assert!(repo::clone("file:///etc", &d.join("x"), &no).unwrap_err().contains("not a repository"));
    if !proc::have("git") {
        return;
    }
    // a real clone needs the network; this checks git runs and fails cleanly without prompting
    let e = repo::clone("https://github.com/this-owner-does-not-exist-hurairah/nope", &d.join("y"), &no);
    assert!(e.is_err());
    let _ = fs::remove_dir_all(d);
}
