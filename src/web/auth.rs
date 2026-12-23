// Who may open the page (Door): with the password given with --password, anyone with --no-password, or, by default,
// with a 6-digit PIN, new each run and shown only in the terminal; typed once in a browser,
// it gives that browser a long random token in a cookie. Five wrong PINs lock the door for a minute, and each
// lock after that lasts twice as long, so the million PINs cannot be tried in any useful time. A password has the
// same lock.

use super::crypto::rand;
use super::crypto::sha256::same;
use std::time::{Duration, Instant};

pub const TRIES: u32 = 5;
const LOCK: Duration = Duration::from_secs(60);
const MAX_TOKENS: usize = 32;

// how the page opens
#[derive(Debug, Clone, PartialEq)]
pub enum Door {
    Pin,
    Password(String),
    Open,
}

pub struct Auth {
    door: Door,
    pin: String, // the PIN, or the password
    tokens: Vec<String>, // newest last
    fails: u32,          // wrong PINs since the last lock (or the last right one)
    locks: u32,          // locks so far
    until: Option<Instant>,
}

#[derive(Debug, PartialEq)]
pub enum Refused {
    Locked(u64),  // seconds left
    Wrong(u32),   // tries left before a lock
}

// a 6-digit PIN with every value equally likely
pub fn new_pin() -> std::io::Result<String> {
    loop {
        let b = rand::bytes::<4>()?;
        let v = u32::from_le_bytes(b);
        if v < 4_294_000_000 {
            return Ok(format!("{:06}", v % 1_000_000));
        }
    }
}

impl Auth {
    pub fn new() -> std::io::Result<Auth> {
        Ok(Auth::with_pin(&new_pin()?))
    }

    pub fn with_door(door: &Door) -> std::io::Result<Auth> {
        Ok(match door {
            Door::Pin => Auth::new()?,
            Door::Password(p) => Auth { door: door.clone(), ..Auth::with_pin(p.trim()) },
            Door::Open => Auth { door: Door::Open, ..Auth::with_pin("") },
        })
    }

    pub fn open(&self) -> bool {
        self.door == Door::Open
    }

    // what the page asks for
    pub fn kind(&self) -> &'static str {
        match self.door {
            Door::Pin => "pin",
            Door::Password(_) => "password",
            Door::Open => "open",
        }
    }

    pub fn with_pin(pin: &str) -> Auth {
        Auth { door: Door::Pin, pin: pin.to_string(), tokens: Vec::new(), fails: 0, locks: 0, until: None }
    }

    pub fn pin(&self) -> &str {
        &self.pin
    }

    pub fn login(&mut self, pin: &str, now: Instant) -> Result<String, Refused> {
        if let Some(u) = self.until {
            if now < u {
                return Err(Refused::Locked((u - now).as_secs().max(1)));
            }
            self.until = None;
        }
        // spaces typed into a PIN are left out; a password is taken as it is, but for spaces around it
        let pin: String = if self.door == Door::Pin { pin.chars().filter(|c| c.is_ascii_digit()).collect() } else { pin.trim().to_string() };
        if !same(pin.as_bytes(), self.pin.as_bytes()) {
            self.fails += 1;
            if self.fails >= TRIES {
                self.fails = 0;
                let lock = LOCK * 2u32.pow(self.locks.min(10));
                self.locks += 1;
                self.until = Some(now + lock);
                return Err(Refused::Locked(lock.as_secs()));
            }
            return Err(Refused::Wrong(TRIES - self.fails));
        }
        self.fails = 0;
        let token = rand::hex(&rand::bytes::<32>().map_err(|_| Refused::Wrong(TRIES - self.fails))?);
        self.tokens.push(token.clone());
        if self.tokens.len() > MAX_TOKENS {
            self.tokens.remove(0);
        }
        Ok(token)
    }

    pub fn check(&self, token: &str) -> bool {
        if self.open() {
            return true;
        }
        let mut ok = false;
        for t in &self.tokens {
            ok |= same(t.as_bytes(), token.as_bytes());
        }
        ok
    }

    // every browser has to type the PIN again (and a new PIN is in force)
    pub fn reset(&mut self, pin: &str) {
        *self = Auth::with_pin(pin);
    }
}

pub const COOKIE: &str = "hurairah";

// the Set-Cookie value: only for this page, not readable by scripts, not sent from other sites
pub fn cookie(token: &str, https: bool) -> String {
    format!("{}={}; Path=/; HttpOnly; SameSite=Strict{}", COOKIE, token, if https { "; Secure" } else { "" })
}
