fn main() -> gtk4::glib::ExitCode {
    // Must run before GTK opens the Wayland display: gtk4-layer-shell has to
    // sit in the dynamic symbol scope ahead of libwayland.
    llama_shell::ui::layer_shell::preload_and_reexec();
    llama_shell::app::run()
}
