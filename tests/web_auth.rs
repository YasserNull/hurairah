// The web page's door: the PIN, the tokens, the lock.
use hurairah::web::auth::*;
use std::time::{Duration, Instant};

#[test]
fn pins_are_six_digits() {
    for _ in 0..50 {
        let p = new_pin().unwrap();
        assert_eq!(p.len(), 6);
        assert!(p.chars().all(|c| c.is_ascii_digit()));
    }
}

#[test]
fn right_pin_gives_a_token_that_checks() {
    let mut a = Auth::with_pin("123456");
    let t0 = Instant::now();
    assert!(!a.check(""));
    let tok = a.login("123 456", t0).unwrap(); // spaces typed in are ignored
    assert_eq!(tok.len(), 64);
    assert!(a.check(&tok));
    assert!(!a.check(&tok[..63]));
    let tok2 = a.login("123456", t0).unwrap();
    assert!(a.check(&tok) && a.check(&tok2) && tok != tok2);
    a.reset("654321");
    assert!(!a.check(&tok));
    assert_eq!(a.pin(), "654321");
}

#[test]
fn five_wrong_lock_and_the_lock_doubles() {
    let mut a = Auth::with_pin("123456");
    let t0 = Instant::now();
    for left in (1..TRIES).rev() {
        assert_eq!(a.login("000000", t0), Err(Refused::Wrong(left)));
    }
    assert_eq!(a.login("000000", t0), Err(Refused::Locked(60)));
    // locked: even the right PIN waits
    assert!(matches!(a.login("123456", t0 + Duration::from_secs(30)), Err(Refused::Locked(_))));
    // after the minute, five more tries, then two minutes
    let t1 = t0 + Duration::from_secs(61);
    for _ in 1..TRIES {
        assert!(matches!(a.login("111111", t1), Err(Refused::Wrong(_))));
    }
    assert_eq!(a.login("111111", t1), Err(Refused::Locked(120)));
    assert!(a.login("123456", t1 + Duration::from_secs(121)).is_ok());
}

#[test]
fn cookie_is_strict_and_http_only() {
    let c = cookie("abc", true);
    assert!(c.starts_with("hurairah=abc; Path=/; HttpOnly; SameSite=Strict"));
    assert!(c.ends_with("; Secure"));
    assert!(!cookie("abc", false).contains("Secure"));
}

#[test]
fn a_password_is_taken_as_written_and_no_password_lets_anyone_in() {
    let t0 = Instant::now();
    let mut a = Auth::with_door(&Door::Password("Open 12 sesame".into())).unwrap();
    assert_eq!(a.kind(), "password");
    assert!(!a.check(""));
    assert_eq!(a.login("12", t0), Err(Refused::Wrong(TRIES - 1)));
    assert!(a.login("open 12 sesame", t0).is_err());
    let tok = a.login(" Open 12 sesame ", t0).unwrap();
    assert!(a.check(&tok) && !a.check("x"));
    let a = Auth::with_door(&Door::Open).unwrap();
    assert!(a.open() && a.check(""));
    assert_eq!(Auth::with_door(&Door::Pin).unwrap().pin().len(), 6);
}
