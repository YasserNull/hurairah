// Build and test errors read from a command's output (file, line, message), grouped by the function they are
// in, and the prompts that make them fix steps.
use hurairah::tools::errors::{self, Error};
use std::fs;
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hurairah-errors-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("src")).unwrap();
    d
}

fn e(file: &str, line: usize, msg: &str) -> Error {
    Error { file: file.into(), line, msg: msg.into() }
}

const RS: &str = "fn main() {\n    let a = 1;\n    run(a);\n}\n\nfn run(x: i32) {\n    let y = x;\n    println!(\"{}\", z);\n    println!(\"{}\", w);\n}\n";

#[test]
fn compiler_and_test_runner_forms() {
    let d = tmp("forms");
    fs::write(d.join("src/main.rs"), RS).unwrap();
    fs::write(d.join("src/a.c"), "int main() {}\n").unwrap();
    fs::write(d.join("src/a.ts"), "let x: number = 'a';\n").unwrap();
    fs::write(d.join("src/a.py"), "def f():\n    return y\n").unwrap();
    let rustc = "   Compiling x v0.1.0\nwarning: unused variable: `y`\n --> src/main.rs:7:9\n\nerror[E0425]: cannot find value `z` in this scope\n --> src/main.rs:8:20\n  |\n8 |     println!(\"{}\", z);\n\nerror: could not compile `x`\n";
    assert_eq!(errors::parse(rustc, &d), vec![e("src/main.rs", 8, "cannot find value `z` in this scope")]);
    let gcc = "src/a.c:1:5: warning: unused\nsrc/a.c:1:13: error: expected ';' before '}' token\n./src/a.c:1: fatal error: x.h: No such file\n/usr/include/stdio.h:3:1: error: not ours\n";
    assert_eq!(errors::parse(gcc, &d), vec![e("src/a.c", 1, "expected ';' before '}' token"), e("src/a.c", 1, "x.h: No such file")]);
    let tsc = "src/a.ts(1,5): error TS2322: Type 'string' is not assignable to type 'number'.\n";
    assert_eq!(errors::parse(tsc, &d), vec![e("src/a.ts", 1, "error TS2322: Type 'string' is not assignable to type 'number'.")]);
    let py = "Traceback (most recent call last):\n  File \"/usr/lib/python3/runpy.py\", line 9, in run\n  File \"src/a.py\", line 2, in f\n    return y\nNameError: name 'y' is not defined\n";
    assert_eq!(errors::parse(py, &d), vec![e("src/a.py", 2, "NameError: name 'y' is not defined")]);
    let panic = "running 1 test\nthread 'tests::t' panicked at src/main.rs:3:5:\nassertion `left == right` failed\n";
    assert_eq!(errors::parse(panic, &d), vec![e("src/main.rs", 3, "assertion `left == right` failed")]);
    // a file that is not there, and lines that only look alike, are not errors
    assert!(errors::parse("src/gone.rs:3:1: error: x\nsee http://x:80/y\ntime: 12:30: done\n", &d).is_empty());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn only_a_failed_command_has_errors() {
    let d = tmp("failed");
    fs::write(d.join("src/main.rs"), RS).unwrap();
    let out = "src/main.rs:8:20: error: z\n";
    assert_eq!(errors::exit_code("exit code 101 after 0.4s\nx"), Some(101));
    assert_eq!(errors::failed(&format!("exit code 1 after 0.4s\n{}", out), &d).len(), 1);
    assert!(errors::failed(&format!("exit code 0 after 0.4s\n{}", out), &d).is_empty());
    assert!(errors::failed(&format!("stopped: the time limit after 60.0s\n{}", out), &d).is_empty());
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn errors_in_one_function_are_one_group_and_get_their_lines() {
    let d = tmp("group");
    fs::write(d.join("src/main.rs"), RS).unwrap();
    let errs = vec![e("src/main.rs", 8, "z"), e("src/main.rs", 9, "w"), e("src/main.rs", 3, "run")];
    let g = errors::group(&errs, &d);
    assert_eq!(g.len(), 2, "{:?}", g);
    assert_eq!(g[0].func, Some((6, "fn run(x: i32)".to_string())));
    assert_eq!(g[0].places(), "src/main.rs:8, src/main.rs:9");
    assert_eq!(g[1].func.as_ref().map(|f| f.0), Some(1));
    // the lines around the error, numbered, the error's line marked
    let s = errors::snippet(&d, &errs[0]);
    assert!(s.starts_with("src/main.rs (lines 1-10):") && s.contains("    8>|     println!(\"{}\", z);") && s.contains("    6 | fn run(x: i32) {"), "{}", s);
    // a long file: 20 lines each side, and the function's first line above them
    let long: String = std::iter::once("fn big() {\n".to_string()).chain((2..=100).map(|i| format!("    let v{} = {};\n", i, i))).collect();
    fs::write(d.join("src/big.rs"), long).unwrap();
    let s = errors::snippet(&d, &e("src/big.rs", 60, "x"));
    assert!(s.starts_with("src/big.rs (lines 40-80):\n    1 | fn big() {\n  ... |\n   40 |"), "{}", s);
    assert!(!s.contains("   39 |") && !s.contains("   81 |"), "{}", s);
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn the_planner_turn_and_the_fix_steps() {
    let d = tmp("prompts");
    fs::write(d.join("src/main.rs"), RS).unwrap();
    let errs = vec![e("src/main.rs", 8, "cannot find value `z`"), e("src/main.rs", 9, "cannot find value `w`")];
    let groups = errors::group(&errs, &d);
    let p = errors::plan_prompt("cargo build", &groups, Some("PLANNER TEXT"));
    assert!(p.contains("`cargo build` failed with 2 errors") && p.contains("1. src/main.rs in `fn run(x: i32)` (line 6)") && p.contains("   - src/main.rs:8: cannot find value `z`"), "{}", p);
    assert!(p.contains("one step per error, or one per group") && p.contains("Write only the to-do list") && p.ends_with("PLANNER TEXT"), "{}", p);
    // the step made by code when the planner left a group out
    let t = errors::step_text(&groups[0], "cargo build");
    assert_eq!(t, "Fix src/main.rs:8, src/main.rs:9 in `fn run(x: i32)`: cannot find value `z`; cannot find value `w` (check: cargo build)");
    // a step's errors are the ones its text names (src/main.rs:8, not src/main.rs:80)
    assert_eq!(errors::in_step("Fix src/main.rs:8 (the missing z)", &errs).len(), 1);
    assert!(errors::in_step("Fix src/main.rs:80", &errs).is_empty());
    assert_eq!(errors::missing(&groups, &["Fix src/main.rs:9 and its neighbour"]).len(), 0);
    assert_eq!(errors::missing(&groups, &["Write the docs"]).len(), 1);
    let refs: Vec<&Error> = errs.iter().collect();
    let f = errors::fix_prompt(0, 3, "Fix src/main.rs:8", &refs, &[errors::snippet(&d, &errs[0])], "cargo build");
    assert!(f.starts_with("Step 1 of 3 on the to-do list: Fix src/main.rs:8\nThis step fixes 2 errors that `cargo build` gave:"), "{}", f);
    assert!(f.contains("with the edit tool") && f.contains("Do not write the file again") && f.contains("run `cargo build` again as this step's check"), "{}", f);
    let _ = fs::remove_dir_all(&d);
}
