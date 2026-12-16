#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod cli;
mod engine;
mod ff;
mod frames;
mod gui;
mod i18n;
mod plan;
mod probe;
mod shorts;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = if args.first().is_some_and(|a| cli::VERBS.contains(&a.as_str())) {
        use_parent_console();
        cli::run(&args)
    } else {
        gui::run(args)
    };
    std::process::exit(code);
}

/// The program has no console of its own; started from a terminal it writes into that one.
fn use_parent_console() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn AttachConsole(pid: u32) -> i32;
        }
        unsafe { AttachConsole(u32::MAX) };
    }
}
