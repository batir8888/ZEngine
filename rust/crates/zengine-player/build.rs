//! Exports the discrete-GPU request of `zengine_platform::prefer_discrete_gpu!` from the executable and embeds its icon.

#[path = "../../build-support/win_icon.rs"]
mod win_icon;

fn main() {
    win_icon::embed(std::path::Path::new("../../../assets/branding/zengine-player.ico"));
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    if windows && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        for name in ["NvOptimusEnablement", "AmdPowerXpressRequestHighPerformance"] {
            println!("cargo:rustc-link-arg-bins=/EXPORT:{name}");
        }
    }
}
