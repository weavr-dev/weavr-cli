use std::process::ExitCode;

fn main() -> ExitCode {
    match std::env::current_exe() {
        Ok(program) => weavr_cli::commands::run(std::env::args_os(), &program),
        Err(_) => ExitCode::FAILURE,
    }
}
