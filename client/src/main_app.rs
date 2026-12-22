//! still without a terminal window. Everything else is in main.rs.
#![windows_subsystem = "windows"]

#[path = "main.rs"]
mod still;

fn main() -> std::process::ExitCode {
    still::main()
}
