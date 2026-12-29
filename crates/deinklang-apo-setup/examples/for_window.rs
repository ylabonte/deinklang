//! Has the setup work the way the window does, and prints what the window
//! would learn of it. For trying that on a Windows machine without the window:
//!
//! ```text
//! for_window PATH\TO\deinklang-apo-setup.exe install [GUID] [--replace] [--allow-unsigned]
//! for_window PATH\TO\deinklang-apo-setup.exe uninstall
//! for_window PATH\TO\deinklang-apo-setup.exe start-audio
//! ```
//!
//! This changes the machine, as the setup does.

#[cfg(windows)]
fn main() {
    use std::time::{Duration, Instant};

    use deinklang_apo_setup::Setup;
    use deinklang_service::attach::{Attacher, Job, State};
    use windows::Win32::System::Console::GetConsoleWindow;

    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| arguments.iter().any(|argument| argument == flag);
    let job = match arguments.get(1).map(String::as_str) {
        Some("install") => Job::Attach {
            microphone: arguments.get(2).filter(|it| !it.starts_with("--")).cloned(),
            replace: has("--replace"),
            consent: has("--allow-unsigned"),
        },
        Some("uninstall") => Job::Remove,
        Some("start-audio") => Job::StartSound,
        _ => return println!("The setup's path, and install, uninstall or start-audio"),
    };
    let program = std::path::absolute(&arguments[0]).expect("a path");
    // SAFETY: takes nothing and cannot fail; without a console it is null.
    let owner = unsafe { GetConsoleWindow() };
    let setup = Setup::new(program, owner.0 as isize, |line| println!("log: {line}"));

    let begun = Instant::now();
    let mut attaching = setup.begin(job);
    let mut before = None;
    loop {
        let state = attaching.state();
        if before != Some(state) {
            println!("{:6.1} s  {state:?}", begun.elapsed().as_secs_f32());
            before = Some(state);
        }
        if let State::Over(_) = state {
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(not(windows))]
fn main() {
    println!("There is a setup on Windows only.");
}
