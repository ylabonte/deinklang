//! Starts the service as a program, which is the same wherever there are
//! programs.

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{Launched, Launcher, Order};

/// Starts services as programs.
pub struct ProgramLauncher {
    command: Box<dyn Fn(&Order) -> Command + Send>,
}

impl ProgramLauncher {
    /// A launcher that runs what `command` makes of an order.
    pub fn new(command: impl Fn(&Order) -> Command + Send + 'static) -> Self {
        Self {
            command: Box::new(command),
        }
    }
}

struct Program {
    ended: Arc<AtomicBool>,
}

impl Launched for Program {
    fn ended(&mut self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }
}

impl Launcher for ProgramLauncher {
    fn launch(&self, order: &Order) -> Result<Box<dyn Launched>, String> {
        let mut command = (self.command)(order);
        // What it has to say goes where the window's own words go, on a
        // system where a window has such a place.
        command.stdin(Stdio::null()).stdout(Stdio::null());
        #[cfg(windows)]
        super::windows::cut_loose(&mut command);
        let words = |error: std::io::Error| error.to_string();
        let mut child = command.spawn().map_err(words)?;
        let ended = Arc::new(AtomicBool::new(false));
        let wait = {
            let ended = ended.clone();
            move || {
                // Waited for, so that nothing of it is left when it ends.
                let _ = child.wait();
                ended.store(true, Ordering::SeqCst);
            }
        };
        let builder = std::thread::Builder::new().name("deinklang-child".into());
        builder.spawn(wait).map_err(words)?;
        Ok(Box::new(Program { ended }))
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::proto::Lifetime;
    use crate::server::testing::{PATIENCE, eventually};

    /// Names the file for the program that is started to write to. It stays
    /// until that file has gone.
    const REPORT_VARIABLE: &str = "DEINKLANG_TEST_REPORT";

    /// This test program, to run the test `name` of this module and no other.
    fn only(name: &str) -> Command {
        let (_, module) = module_path!().split_once("::").unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", &format!("{module}::{name}")]);
        command
    }

    /// Whether this program has a console, whose end would be its own.
    #[cfg(windows)]
    fn on_a_console() -> bool {
        // SAFETY: takes nothing. Without a console there is no code page.
        unsafe { windows::Win32::System::Console::GetConsoleCP() != 0 }
    }

    /// Elsewhere the service leaves the terminal by itself
    /// ([`crate::host::Host::detach`]).
    #[cfg(not(windows))]
    fn on_a_console() -> bool {
        false
    }

    /// Runs the test `name` once more in a program that has a console, if
    /// this one has none: without one, a program that is started could not
    /// have got it from here. Whether it did so.
    #[cfg(windows)]
    fn ran_on_a_console(name: &str) -> bool {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::Threading::CREATE_NO_WINDOW;

        const AGAIN: &str = "DEINKLANG_TEST_ON_A_CONSOLE";
        if on_a_console() {
            return false;
        }
        assert!(std::env::var_os(AGAIN).is_none(), "still without a console");
        let mut again = only(name);
        // It is the window that it does not get; it has a console.
        again.env(AGAIN, "1").creation_flags(CREATE_NO_WINDOW.0);
        let ran = again.output().unwrap();
        assert!(
            ran.status.success(),
            "{}",
            String::from_utf8_lossy(&ran.stdout)
        );
        true
    }

    #[test]
    fn a_program_is_started_as_ordered_and_waited_for() {
        #[cfg(windows)]
        if ran_on_a_console("a_program_is_started_as_ordered_and_waited_for") {
            return;
        }
        // Something to read, which must not get to the program. The input
        // of the test itself may be empty, and would show nothing.
        let (typed, mut typing) = std::io::pipe().unwrap();
        typing.write_all(b"typed").unwrap();
        drop(typing);
        let name = format!("deinklang-started-{}", std::process::id());
        let report = std::env::temp_dir().join(name);
        // One that an earlier run was stopped at.
        let _ = std::fs::remove_file(&report);
        let launcher = ProgramLauncher::new({
            let report = report.clone();
            move |order| {
                let mut command = only("the_program_that_is_started");
                command.stdin(typed.try_clone().unwrap());
                command.env(REPORT_VARIABLE, &report);
                command.env("ORDERED", order.config_file.as_ref().unwrap());
                command
            }
        });
        let order = Order {
            lifetime: Lifetime::Stays,
            config_file: Some("podcast.toml".into()),
        };
        let mut launched = launcher.launch(&order).unwrap();
        let whole = || {
            let said = std::fs::read_to_string(&report).ok();
            said.filter(|said| said.ends_with('.'))
        };
        let said = eventually("the program to say something", whole);
        // It is still there, and is not taken for one that has ended. Whoever
        // does not wait for it has said so by now.
        std::thread::sleep(Duration::from_millis(50));
        let ended_early = launched.ended();
        std::fs::remove_file(&report).unwrap();
        assert!(!ended_early);
        assert_eq!(said, "podcast.toml, input \"\", console false.");
        eventually("the program to end", || launched.ended().then_some(()));
    }

    /// Nothing as a test of its own; started by the test above.
    #[test]
    fn the_program_that_is_started() {
        let Some(report) = std::env::var_os(REPORT_VARIABLE).map(PathBuf::from) else {
            return;
        };
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input).unwrap();
        let ordered = std::env::var("ORDERED").unwrap();
        let console = on_a_console();
        let said = format!("{ordered}, input {input:?}, console {console}.");
        std::fs::write(&report, said).unwrap();
        let give_up = Instant::now() + PATIENCE;
        while report.exists() && Instant::now() < give_up {
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_program_that_is_not_there_is_not_started() {
        let nothing = ProgramLauncher::new(|_| Command::new("/nonexistent/program"));
        let order = Order::lasting(Lifetime::Stays);
        let said = nothing.launch(&order).err().unwrap();
        assert!(!said.is_empty());
    }
}
