//! Gives the program file its icon, version and manifest on Windows.

#[path = "../deinklang-windows/build/resources.rs"]
mod resources;

fn main() {
    resources::embed("deinklang", "Deinklang", Some("assets/deinklang.ico"));
}
