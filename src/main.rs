#![windows_subsystem = "windows"]
#![forbid(unsafe_code)]

fn main() -> std::process::ExitCode {
    // Panic messages can contain values from the user's session.
    std::panic::set_hook(Box::new(|_| {}));
    win_prompt::run()
}
