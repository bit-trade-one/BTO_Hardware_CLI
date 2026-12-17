mod cli;
mod error;
mod hid;
mod mcp;
mod products;
mod trace;

fn main() {
    let t = std::time::Instant::now();
    let code = cli::run(cli::command().get_matches());
    trace::trace("main", t);
    std::process::exit(code);
}
