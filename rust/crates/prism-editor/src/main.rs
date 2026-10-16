//! Prism Editor executable (C++ `main.cpp`): `prism-editor [project] [options]`.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(prism_editor::main_with_args(args));
}
