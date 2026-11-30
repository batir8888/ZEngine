//! Exports the discrete-GPU request of `zengine_platform::prefer_discrete_gpu!` from the executable and embeds its
//! icon, version resource and build id.

#[path = "../../build-support/exe_info.rs"]
mod exe_info;

fn main() {
    exe_info::embed(exe_info::Exe {
        icon: Some("../../../assets/branding/zengine-editor.ico"),
        description: "ZEngine Editor",
        file_name: "zengine-editor.exe",
    });
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    if windows && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        for name in ["NvOptimusEnablement", "AmdPowerXpressRequestHighPerformance"] {
            println!("cargo:rustc-link-arg-bins=/EXPORT:{name}");
        }
    }
}
