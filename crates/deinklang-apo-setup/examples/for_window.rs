//! Has the setup work the way the window does, and prints what the window
//! would learn of it. For trying that on a Windows machine without the window:
//!
//! ```text
//! for_window PATH\TO\deinklang-apo-setup.exe install [--endpoint GUID] [--allow-unsigned]
//! for_window PATH\TO\deinklang-apo-setup.exe uninstall
//! for_window PATH\TO\deinklang-apo-setup.exe start-audio
//! ```
//!
//! It takes what the setup itself takes, as far as the window can ask for it, and
//! refuses the rest. `install` always means `--replace`, given or not, because the
//! window has no way to ask for less. This changes the machine, as the setup does.

#[cfg(windows)]
fn main() {
    use std::time::{Duration, Instant};

    use deinklang_apo_setup::Setup;
    use deinklang_apo_setup::args::{self, Command};
    use deinklang_service::attach::{Attacher, Job, State};
    use windows::Win32::System::Console::GetConsoleWindow;

    let mut arguments = std::env::args().skip(1);
    let program = arguments.next().unwrap_or_default();
    let job = match args::parse(arguments).map(|read| read.command) {
        Ok(Command::Install {
            endpoint: microphone,
            replace: _,
            allow_unsigned: consent,
            mode: None,
            slot: None,
            verify: true,
            downgrade: false,
            library: None,
        }) => Job::Attach {
            microphone,
            consent,
        },
        Ok(Command::Uninstall) => Job::Remove,
        Ok(Command::StartAudio) => Job::StartSound,
        Err(reason) => return println!("{reason}"),
        Ok(_) => return println!("Nothing the window asks for; see the head of this program"),
    };
    let program = std::path::absolute(program).expect("a path");
    // SAFETY: takes nothing and cannot fail; without a console it is null.
    let owner = unsafe { GetConsoleWindow() };
    let setup = Setup::new(program, owner.0 as isize, |line| println!("log: {line}"));

    println!(
        "warning: {:?}, folder: {:?}",
        setup.warning(),
        setup.folder()
    );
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
