fn main() -> gtk4::glib::ExitCode {
    use gtk4::glib::ExitCode;

    if let Some(argument) = std::env::args().nth(1) {
        match argument.as_str() {
            "--version" | "-V" => {
                println!("llama-app {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--integrate" => return report(llama_shell::desktop_entry::install()),
            "--remove-integration" => {
                let autostart = llama_shell::autostart::disable();
                let desktop = llama_shell::desktop_entry::remove();
                return report(autostart.and(desktop));
            }
            "--help" | "-h" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                eprintln!("llama-app: unknown option `{other}` (try --help)");
                return ExitCode::FAILURE;
            }
            _ => {}
        }
    }

    // Must run before GTK opens the Wayland display: gtk4-layer-shell has to
    // sit in the dynamic symbol scope ahead of libwayland.
    llama_shell::ui::layer_shell::preload_and_reexec();
    llama_shell::app::run()
}

/// Prints the result of a desktop-integration command.
fn report(result: std::io::Result<()>) -> gtk4::glib::ExitCode {
    match result {
        Ok(()) => gtk4::glib::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("llama-app: {error}");
            gtk4::glib::ExitCode::FAILURE
        }
    }
}

fn print_help() {
    println!(
        "Llama for Linux — local llama.cpp models in a tray app\n\
         \n\
         Usage:\n\
         \x20 llama-app                      Start the app\n\
         \x20 llama-app --integrate          Install the launcher entry and icon\n\
         \x20 llama-app --remove-integration Remove the launcher entry and icon\n\
         \x20 llama-app --version            Print the version\n\
         \x20 llama-app --help               Show this help\n\
         \n\
         Install and uninstall: https://github.com/AnuAnu22/Llama-Arch-Linux"
    );
}
