#![forbid(unsafe_code)]

#[path = "../bench/mod.rs"]
mod bench;

fn main() -> std::io::Result<()> {
    bench::run(false)
}
