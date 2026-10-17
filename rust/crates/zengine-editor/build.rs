//! Embeds the executable's icon.

#[path = "../../build-support/win_icon.rs"]
mod win_icon;

fn main() {
    win_icon::embed(std::path::Path::new("../../../assets/branding/zengine-editor.ico"));
}
