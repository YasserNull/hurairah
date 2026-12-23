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
    let web = a.web.map(|port| hurairah::repl::WebPlan { port, plain: a.web_plain, door: a.web_door.clone() });
    let ep = Endpoint { ip: a.ip, port: a.port, key: a.key };
    let (searx, time) = (a.searx, a.time);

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
    // /props fills what /v1/models left out (llama-server's thinking levels, older servers' context length)
    let mut model = model;
    let p = api::props(&ep);
    if model.efforts.is_empty() {
        model.efforts = p.levels;
    }
    if model.ctx.is_none() {
        model.ctx = p.ctx;
    }
    model.vision |= p.vision;

    let template = p.template.clone();
    let jasosa = p.jasosa.clone();
    if let Err(e) = Repl::new(ep, model, p.build).research_options(searx, time).tool_template(template.as_deref()).jasosa(jasosa).project(hurairah::project::here()).web(web).run() {
        eprintln!("hurairah: {}", e);
        std::process::exit(1);
    }
}
