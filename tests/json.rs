use hurairah::json::{parse, Json};

#[test]
fn round_trip() {
    let src = r#"{"a":1,"b":[true,false,null],"c":"x\"y\\z\n","d":-2.5,"e":{}}"#;
    let v = parse(src).unwrap();
    assert_eq!(v.dump(), src);
}

#[test]
fn unicode() {
    // Arabic as raw UTF-8, escaped BMP, and a surrogate pair (emoji)
    let v = parse(r#"["هريرة","\u0647\u0631","\ud83d\ude00","\ud800x"]"#).unwrap();
    assert_eq!(v.at(0).unwrap().as_str(), Some("هريرة"));
    assert_eq!(v.at(1).unwrap().as_str(), Some("هر"));
    assert_eq!(v.at(2).unwrap().as_str(), Some("😀"));
    assert_eq!(v.at(3).unwrap().as_str(), Some("\u{FFFD}x"));
}

#[test]
fn control_chars_escaped() {
    assert_eq!(Json::str("a\u{1}b\tc").dump(), r#""a\u0001b\tc""#);
}

#[test]
fn numbers() {
    assert_eq!(parse("1e3").unwrap(), Json::Num(1000.0));
    assert_eq!(Json::Num(3.0).dump(), "3");
    assert_eq!(Json::Num(0.25).dump(), "0.25");
    assert_eq!(Json::Num(f64::NAN).dump(), "null");
}

#[test]
fn rejects_bad_input() {
    for bad in ["", "{", "[1,]", "{\"a\"}", "\"abc", "tru", "1 2", "\"a\nb\"", "{\"a\":1,}", "[\"\\x\"]"] {
        assert!(parse(bad).is_err(), "should reject {:?}", bad);
    }
}

#[test]
fn depth_limit() {
    let deep = "[".repeat(10_000) + &"]".repeat(10_000);
    assert!(parse(&deep).is_err());
    let ok = "[".repeat(100) + &"]".repeat(100);
    assert!(parse(&ok).is_ok());
}

#[test]
fn access() {
    let v = parse(r#"{"choices":[{"delta":{"content":"hi"}}]}"#).unwrap();
    let c = v.get("choices").and_then(|c| c.at(0)).and_then(|c| c.get("delta")).and_then(|d| d.get("content"));
    assert_eq!(c.and_then(|c| c.as_str()), Some("hi"));
    assert!(v.get("nope").is_none());
}
