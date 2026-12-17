use hurairah::api;
use hurairah::args::{self, Parsed};
use hurairah::http::Endpoint;
use hurairah::repl::Repl;

fn main() {
    let a = match args::parse(std::env::args().skip(1)) {
        Ok(Parsed::Run(a)) => a,
        Ok(Parsed::Help) => {
            println!("{}", args::USAGE);
            return;
        }
        Err(e) => {
            eprintln!("hurairah: {}\n\n{}", e, args::USAGE);
            std::process::exit(2);
        }
    };
    let ep = Endpoint { ip: a.ip, port: a.port, key: a.key };

    // the model list tells us the name to send and the thinking levels it accepts
    let models = match api::models(&ep) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("hurairah: {}", e);
            std::process::exit(1);
        }
    };
    // no --model: the server tells us which model is loaded
    let model = match api::pick_model(&models, a.model.as_deref()) {
        Some(m) => m,
        None => {
            eprintln!("hurairah: the server lists no model; pass --model NAME");
            std::process::exit(1);
        }
    };
    let mut model = model;
    if model.efforts.is_empty() {
        model.efforts = api::props_levels(&ep); // llama-server lists its levels there
    }

    if let Err(e) = Repl::new(ep, model).run() {
        eprintln!("hurairah: {}", e);
        std::process::exit(1);
    }
}
