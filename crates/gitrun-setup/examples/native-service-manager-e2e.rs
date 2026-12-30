use std::path::Path;

fn main() {
    if let Err(error) = gitrun_setup::ensure_control_manager_service_with_binary(
        None,
        Path::new("/usr/bin/gitrun"),
    ) {
        eprintln!("native service-manager installation failed: {error}");
        std::process::exit(1);
    }
    println!("native service-manager installation PASS");
}
