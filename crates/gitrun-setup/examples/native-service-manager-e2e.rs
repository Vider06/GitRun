use std::path::Path;

fn main() {
    let result = if std::env::args().nth(1).as_deref() == Some("--start-control-manager") {
        gitrun_setup::start_control_manager_service()
    } else {
        gitrun_setup::prepare_system_directories(None).and_then(|()| {
            gitrun_setup::ensure_control_manager_service_with_binary(
                None,
                Path::new("/usr/bin/gitrun"),
            )
        })
    };
    if let Err(error) = result {
        eprintln!("native service-manager operation failed: {error}");
        std::process::exit(1);
    }
    println!("native service-manager operation PASS");
}
