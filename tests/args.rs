use hurairah::web::auth::Door;
use hurairah::args::{parse, Args, Parsed};

fn p(v: &[&str]) -> Result<Parsed, String> {
    parse(v.iter().map(|s| s.to_string()))
}

#[test]
fn defaults() {
    let want = Args { ip: "127.0.0.1".into(), port: 8080, model: None, key: None, searx: None, time: None, web: None, web_plain: false, web_door: Door::Pin };
    assert_eq!(p(&[]), Ok(Parsed::Run(want)));
}

#[test]
fn all_flags_both_forms() {
    let got = p(&["--ip", "192.168.1.5", "--port=9000", "--model", "qwen4", "--key=abc"]).unwrap();
    let want = Args { ip: "192.168.1.5".into(), port: 9000, model: Some("qwen4".into()), key: Some("abc".into()), searx: None, time: None, web: None, web_plain: false, web_door: Door::Pin };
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
    let want = Args { ip: "127.0.0.1".into(), port: 8080, model: None, key: None, searx: Some("http://127.0.0.1:8888".into()), time: Some(90), web: None, web_plain: false, web_door: Door::Pin };
    assert_eq!(got, Parsed::Run(want));
    assert!(p(&["--searx", "127.0.0.1:8888"]).is_err());
    assert!(p(&["--time", "0"]).is_err());
    assert!(p(&["--time", "an hour"]).is_err());
}

#[test]
fn web_with_and_without_a_port() {
    let p = |v: &[&str]| match parse(v.iter().map(|s| s.to_string())).unwrap() {
        Parsed::Run(a) => a,
        Parsed::Help => panic!("help"),
    };
    let a = p(&["--web"]);
    assert_eq!((a.web, a.web_plain), (Some(8765), false));
    let a = p(&["--web", "9000", "--port", "8081"]);
    assert_eq!((a.web, a.port), (Some(9000), 8081));
    // a flag after --web is not its port
    let a = p(&["--web", "--port", "8081"]);
    assert_eq!((a.web, a.port), (Some(8765), 8081));
    let a = p(&["--web=7000"]);
    assert_eq!(a.web, Some(7000));
    let a = p(&["--web-plain"]);
    assert_eq!((a.web, a.web_plain), (Some(8765), true));
    assert!(parse(["--web=0".to_string()]).is_err());
    assert!(parse(["--web=x".to_string()]).is_err());
}

#[test]
fn the_web_pages_port_and_password() {
    let p = |v: &[&str]| parse(v.iter().map(|s| s.to_string()));
    let run = |v: &[&str]| match p(v) {
        Ok(Parsed::Run(a)) => a,
        o => panic!("{:?}", o),
    };
    let a = run(&["--web-port", "9000", "--port", "8081"]);
    assert_eq!((a.web, a.port, a.web_door), (Some(9000), 8081, Door::Pin));
    assert_eq!(run(&["--web-port", "9000", "--web"]).web, Some(9000));
    // digits or words; each of them turns the page on
    let a = run(&["--password", "1234"]);
    assert_eq!((a.web, a.web_door), (Some(8765), Door::Password("1234".into())));
    let a = run(&["--password=open sesame", "--web", "9000"]);
    assert_eq!((a.web, a.web_door), (Some(9000), Door::Password("open sesame".into())));
    let a = run(&["--web", "9000", "--no-password"]);
    assert_eq!((a.web, a.web_door), (Some(9000), Door::Open));
    for bad in [&["--password"][..], &["--password", " "], &["--password", "x", "--no-password"], &["--no-password", "--password", "x"], &["--web-port", "0"], &["--web-port", "x"]] {
        assert!(p(bad).is_err(), "{:?}", bad);
    }
}
