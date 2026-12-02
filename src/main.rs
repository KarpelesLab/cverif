//! cverif command-line interface.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("cverif {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    eprintln!(
        "cverif {}: verification driver not wired up yet",
        env!("CARGO_PKG_VERSION")
    );
    std::process::exit(2);
}
