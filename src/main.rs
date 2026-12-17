use hurairah::args::{self, Parsed};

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
    println!("hurairah -> {}:{} model={:?}", a.ip, a.port, a.model);
}
