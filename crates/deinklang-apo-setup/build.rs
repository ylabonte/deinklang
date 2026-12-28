//! Gives the program file its version and manifest on Windows.

#[path = "../deinklang-windows/build/resources.rs"]
mod resources;

fn main() {
    resources::embed("deinklang-apo-setup", "Deinklang setup", None);
}
