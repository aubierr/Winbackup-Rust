#![cfg_attr(not(test), windows_subsystem = "windows")]

mod cli;
mod config;
mod copy;
mod extras;
mod gui;
mod ops;
mod paths;
mod profiles;
#[cfg(any(test, feature = "selftest"))]
mod selftest;
mod storage;
mod style;
mod util;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        gui::run();
    } else {
        std::process::exit(cli::run(&args));
    }
}
