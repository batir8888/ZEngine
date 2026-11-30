//! Embeds the version resource and the build id of the command line.

#[path = "../../build-support/exe_info.rs"]
mod exe_info;

fn main() {
    exe_info::embed(exe_info::Exe { icon: None, description: "ZEngine Command Line", file_name: "zengine.exe" });
}
