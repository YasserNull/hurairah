use hurairah::args::{parse, Args, Parsed};

fn p(v: &[&str]) -> Result<Parsed, String> {
    parse(v.iter().map(|s| s.to_string()))
}

#[test]
fn defaults() {
    let want = Args { ip: "127.0.0.1".into(), port: 8080, model: None, key: None, searx: None, time: None };
    assert_eq!(p(&[]), Ok(Parsed::Run(want)));
}

#[test]
fn all_flags_both_forms() {
    let got = p(&["--ip", "192.168.1.5", "--port=9000", "--model", "qwen4", "--key=abc"]).unwrap();
    let want = Args { ip: "192.168.1.5".into(), port: 9000, model: Some("qwen4".into()), key: Some("abc".into()), searx: None, time: None };
    assert_eq!(got, Parsed::Run(want));
}

#[test]
fn errors() {
    assert!(p(&["--port", "x"]).is_err());
    assert!(p(&["--port", "0"]).is_err());
    assert!(p(&["--port", "70000"]).is_err());
    assert!(p(&["--ip"]).is_err());
    assert!(p(&["--ip", ""]).is_err());
    assert!(p(&["--what"]).is_err());
}

#[test]
fn help() {
    assert_eq!(p(&["--port", "1", "-h"]), Ok(Parsed::Help));
}

#[test]
fn research_flags() {
    let got = p(&["--searx", "http://127.0.0.1:8888", "--time=90"]).unwrap();
    let want = Args { ip: "127.0.0.1".into(), port: 8080, model: None, key: None, searx: Some("http://127.0.0.1:8888".into()), time: Some(90) };
    assert_eq!(got, Parsed::Run(want));
    assert!(p(&["--searx", "127.0.0.1:8888"]).is_err());
    assert!(p(&["--time", "0"]).is_err());
    assert!(p(&["--time", "an hour"]).is_err());
}
