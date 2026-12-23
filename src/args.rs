// Command line: ./hurairah --ip 127.0.0.1 --port 8080 [--model NAME] [--key KEY] [--searx URL] [--time MIN]
//               [--web [PORT]] [--web-port PORT] [--password TEXT | --no-password] [--web-plain]
// The model is found from the server; --model only overrides it.
// Defaults match PolyStrata's and llama-server's default address.

use crate::web::auth::Door;

pub const USAGE: &str = "usage: hurairah [--ip ADDR] [--port N] [--model NAME] [--key KEY] [--searx URL] [--time MIN] [--web [PORT]]
                [--web-port PORT] [--password TEXT | --no-password] [--web-plain]

  --ip ADDR     server address (default 127.0.0.1)
  --port N      the model server's port (default 8080); the web page's own is --web-port
  --model NAME  use this model instead of the one the server has loaded
  --key KEY     API key, when the server was started with one
  --searx URL   /research searches the web through this SearXNG (default: DuckDuckGo)
  --time MIN    /research stops after MIN minutes with no new fact (default 60)
  --web [PORT]  also open this chat as a web page for other devices on the network, over HTTPS
                (default port 8765); the terminal shows its address and PIN
  --web-port N  the web page's port (the same as --web N)
  --password TEXT  the web page opens with this password, digits or words, in place of a new PIN each run
  --no-password  the web page opens for anyone who can reach it, with no PIN or password
  --web-plain   the web page over plain HTTP, not encrypted (for a test or an old device)
  -h, --help    show this help";

#[derive(Debug, Clone, PartialEq)]
pub struct Args {
    pub ip: String,
    pub port: u16,
    pub model: Option<String>,
    pub key: Option<String>,
    pub searx: Option<String>,
    pub time: Option<u64>, // minutes
    pub web: Option<u16>,  // --web: the web page's port
    pub web_plain: bool,   // --web-plain: HTTP instead of HTTPS
    pub web_door: Door,    // --password, --no-password: how the web page opens (a PIN when neither is given)
}

pub const WEB_PORT: u16 = 8765;

#[derive(Debug, PartialEq)]
pub enum Parsed {
    Run(Args),
    Help,
}

pub fn parse<I: IntoIterator<Item = String>>(argv: I) -> Result<Parsed, String> {
    let mut a = Args { ip: "127.0.0.1".into(), port: 8080, model: None, key: None, searx: None, time: None, web: None, web_plain: false, web_door: Door::Pin };
    let mut it = argv.into_iter().peekable();
    while let Some(arg) = it.next() {
        // accept both "--ip X" and "--ip=X"
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        if name == "-h" || name == "--help" {
            return Ok(Parsed::Help);
        }
        let mut value = || -> Result<String, String> {
            match inline.clone() {
                Some(v) => Ok(v),
                None => it.next().ok_or(format!("{} needs a value", name)),
            }
        };
        // --web takes a port only when one follows
        if name == "--web" {
            let v = match inline.clone() {
                Some(v) => Some(v),
                None => match it.peek() {
                    Some(n) if n.parse::<u16>().is_ok() => it.next(),
                    _ => None,
                },
            };
            a.web = Some(match v {
                Some(v) => match v.parse::<u16>() {
                    Ok(p) if p > 0 => p,
                    _ => return Err(format!("bad --web port: {}", v)),
                },
                None => a.web.unwrap_or(WEB_PORT), // --web-port may have come before it
            });
            continue;
        }
        if name == "--web-plain" {
            a.web_plain = true;
            a.web.get_or_insert(WEB_PORT);
            continue;
        }
        // these three are the web page's, so they turn it on as --web does
        if name == "--no-password" {
            if matches!(a.web_door, Door::Password(_)) {
                return Err("--password and --no-password do not go together".into());
            }
            a.web_door = Door::Open;
            a.web.get_or_insert(WEB_PORT);
            continue;
        }
        if name == "--password" {
            let v = value()?;
            if a.web_door == Door::Open {
                return Err("--password and --no-password do not go together".into());
            }
            if v.trim().is_empty() {
                return Err("--password is empty (--no-password opens the page to anyone)".into());
            }
            a.web_door = Door::Password(v);
            a.web.get_or_insert(WEB_PORT);
            continue;
        }
        if name == "--web-port" {
            let v = value()?;
            a.web = Some(v.parse::<u16>().ok().filter(|p| *p > 0).ok_or(format!("bad --web-port: {}", v))?);
            continue;
        }
        match name.as_str() {
            "--ip" => a.ip = value()?,
            "--port" => {
                let v = value()?;
                a.port = v.parse().map_err(|_| format!("bad port: {}", v))?;
            }
            "--model" => a.model = Some(value()?),
            "--key" => a.key = Some(value()?),
            "--searx" => {
                let v = value()?;
                if !(v.starts_with("http://") || v.starts_with("https://")) {
                    return Err(format!("--searx needs an http:// or https:// address: {}", v));
                }
                a.searx = Some(v);
            }
            "--time" => {
                let v = value()?;
                match v.parse::<u64>() {
                    Ok(n) if n > 0 => a.time = Some(n),
                    _ => return Err(format!("bad --time (minutes, 1 or more): {}", v)),
                }
            }
            _ => return Err(format!("unknown argument: {}", arg)),
        }
    }
    if a.ip.is_empty() {
        return Err("--ip is empty".into());
    }
    if a.port == 0 {
        return Err("--port must be 1..65535".into());
    }
    Ok(Parsed::Run(a))
}
