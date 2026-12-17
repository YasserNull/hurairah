// Command line: ./hurairah --ip 127.0.0.1 --port 8080 [--model NAME] [--key KEY] [--searx URL] [--time MIN]
// The model is found from the server; --model only overrides it.
// Defaults match PolyStrata's and llama-server's default address.

pub const USAGE: &str = "usage: hurairah [--ip ADDR] [--port N] [--model NAME] [--key KEY] [--searx URL] [--time MIN]

  --ip ADDR     server address (default 127.0.0.1)
  --port N      server port (default 8080)
  --model NAME  use this model instead of the one the server has loaded
  --key KEY     API key, when the server was started with one
  --searx URL   /research searches the web through this SearXNG (default: DuckDuckGo)
  --time MIN    /research stops after MIN minutes with no new fact (default 60)
  -h, --help    show this help";

#[derive(Debug, Clone, PartialEq)]
pub struct Args {
    pub ip: String,
    pub port: u16,
    pub model: Option<String>,
    pub key: Option<String>,
    pub searx: Option<String>,
    pub time: Option<u64>, // minutes
}

#[derive(Debug, PartialEq)]
pub enum Parsed {
    Run(Args),
    Help,
}

pub fn parse<I: IntoIterator<Item = String>>(argv: I) -> Result<Parsed, String> {
    let mut a = Args { ip: "127.0.0.1".into(), port: 8080, model: None, key: None, searx: None, time: None };
    let mut it = argv.into_iter();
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
