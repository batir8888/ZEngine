//! ZEngine Editor executable (C++ `main.cpp`): `zengine-editor [project] [options]`.

zengine_platform::prefer_discrete_gpu!();

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(zengine_editor::main_with_args(args));
}
