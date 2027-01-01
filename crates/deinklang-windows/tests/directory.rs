//! The directory under `%ProgramData%` and the files in it, on a real file
//! system: what the setup made is taken again, and what somebody else put
//! in its place is refused.
//!
//! These tests need administrator rights. They make a directory that
//! belongs to the administrators, give files away to another owner and
//! create links, none of which an ordinary account may do. So they are
//! left out by default and run where the tests run as an administrator
//! (the CI machine does): `cargo test -- --include-ignored`.
#![cfg(windows)]

use std::fs::File;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use deinklang_dsp::Settings;
use deinklang_windows::trust::Expected;
use deinklang_windows::{Control, Mode, mapping};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW, SDDL_REVISION_1,
    SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    CreateRestrictedToken, CreateWellKnownSid, DISABLE_MAX_PRIVILEGE, ImpersonateLoggedOnUser,
    LABEL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_MAX_SID_SIZE,
    SID_AND_ATTRIBUTES, TOKEN_DUPLICATE, TOKEN_QUERY, WinBuiltinAdministratorsSid,
};
use windows::Win32::Storage::FileSystem::{READ_CONTROL, WRITE_DAC};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{HSTRING, PWSTR};

/// A path of this test's own that does not exist yet.
fn scratch(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "deinklang-directory-test-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    path
}

/// What the setup does before it creates anything.
fn as_the_setup() {
    mapping::own_as_administrators().unwrap();
}

fn control() -> Control {
    Control {
        mode: Mode::Probe,
        original: false,
        settings: Settings::default(),
    }
}

/// Makes the account the tests run as the owner, the way an ordinary user
/// is the owner of what they create.
fn give_to_this_account(path: &Path) {
    let account = std::env::var("USERNAME").unwrap();
    let changed = Command::new("icacls")
        .arg(path)
        .args(["/setowner", &account])
        .output()
        .unwrap();
    assert!(changed.status.success(), "{changed:?}");
}

fn assert_refused(result: io::Result<impl Sized>, because: &str) {
    let Err(error) = result else {
        panic!("accepted, but it {because}");
    };
    assert!(error.to_string().contains(because), "{error}");
}

#[test]
#[ignore = "needs administrator rights"]
fn what_the_setup_made_is_taken_again() {
    as_the_setup();
    let directory = scratch("made");
    mapping::secure_directory(&directory).unwrap();
    // It is there now, it is the administrators', and it is accepted.
    mapping::secure_directory(&directory).unwrap();

    // Looking takes no rights.
    as_an_ordinary_user(|| mapping::verify_directory(&directory)).unwrap();
    mapping::verify_directory(&directory.join("nothing")).unwrap();
    // Whoever goes on to open it learns whether it was there.
    let is_there = |path: &Path| mapping::verify(path, Expected::Directory).unwrap();
    assert!(is_there(&directory) && !is_there(&directory.join("nothing")));

    let file = directory.join("backup.toml");
    mapping::verify_file(&file).unwrap();
    std::fs::write(&file, "version = 1\n").unwrap();
    mapping::verify_file(&file).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "version = 1\n");

    std::fs::create_dir(directory.join("setup.log")).unwrap();
    assert_refused(
        mapping::verify_file(&directory.join("setup.log")),
        "is a directory where a file has to be",
    );
    assert_refused(
        mapping::secure_directory(&file),
        "is a file where a directory has to be",
    );
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
#[ignore = "needs administrator rights"]
fn what_somebody_without_administrator_rights_made_is_refused() {
    as_the_setup();
    let directory = scratch("foreign");
    std::fs::create_dir(&directory).unwrap();
    give_to_this_account(&directory);
    for look in [mapping::secure_directory, mapping::verify_directory] {
        assert_refused(look(&directory), "without administrator rights");
    }

    // The same for a file in a directory that is in order.
    let directory = scratch("foreign-file");
    mapping::secure_directory(&directory).unwrap();
    let file = directory.join("backup.toml");
    std::fs::write(&file, "version = 1\n").unwrap();
    give_to_this_account(&file);
    assert_refused(mapping::verify_file(&file), "without administrator rights");
    std::fs::remove_dir_all(&directory).unwrap();
}

/// Runs `work` with the rights an ordinary program of this account has:
/// the membership in the administrators counts for nothing but refusals,
/// and the privileges are gone. That is the token Windows gives to what an
/// administrator starts without being asked for consent.
fn as_an_ordinary_user<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    // On a thread of its own, because the rights are the thread's and go
    // with it.
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            let mut administrators = [0_u32; SECURITY_MAX_SID_SIZE as usize / 4];
            let mut size = SECURITY_MAX_SID_SIZE;
            let sid = PSID(administrators.as_mut_ptr().cast());
            let mut own = HANDLE::default();
            let mut ordinary = HANDLE::default();
            // SAFETY: the buffer is as long as `size` says and outlives the
            // calls; both tokens are open until they are closed here, and
            // the thread keeps a copy of its own.
            unsafe {
                CreateWellKnownSid(WinBuiltinAdministratorsSid, None, Some(sid), &mut size)
                    .unwrap();
                let access = TOKEN_DUPLICATE | TOKEN_QUERY;
                OpenProcessToken(GetCurrentProcess(), access, &mut own).unwrap();
                let disabled = [SID_AND_ATTRIBUTES {
                    Sid: sid,
                    Attributes: 0,
                }];
                CreateRestrictedToken(
                    own,
                    DISABLE_MAX_PRIVILEGE,
                    Some(&disabled),
                    None,
                    None,
                    &mut ordinary,
                )
                .unwrap();
                ImpersonateLoggedOnUser(ordinary).unwrap();
                CloseHandle(ordinary).unwrap();
                CloseHandle(own).unwrap();
            }
            work()
        });
        worker.join().unwrap()
    })
}

#[test]
#[ignore = "needs administrator rights"]
fn an_ordinary_user_cannot_take_the_lock_of_the_setup() {
    as_the_setup();
    let directory = scratch("lock");
    mapping::secure_directory(&directory).unwrap();
    let path = directory.join("setup.lock");

    // Once the way the setup leaves it, and once found with the access the
    // directory hands down, which lets every user read.
    for found in [false, true] {
        if found {
            std::fs::remove_file(&path).unwrap();
            std::fs::write(&path, "").unwrap();
        }
        let lock = mapping::open_private(&path).unwrap();
        lock.try_lock().unwrap();
        let second = mapping::open_private(&path).unwrap();
        assert!(second.try_lock().is_err(), "two setups at once");
        drop(second);
        drop(lock);
        mapping::open_private(&path).unwrap().try_lock().unwrap();

        // Locking takes a handle that may read or write. Without one, with
        // none that could change the access list, and without the right to
        // remove the file, there is nothing left to try.
        let refused = as_an_ordinary_user(|| {
            let mut refused = vec![
                File::open(&path).map(drop),
                File::options().write(true).open(&path).map(drop),
                std::fs::remove_file(&path),
            ];
            for access in [READ_CONTROL, WRITE_DAC] {
                let opened = File::options().access_mode(access.0).open(&path);
                refused.push(opened.map(drop));
            }
            refused
        });
        for (at, result) in refused.into_iter().enumerate() {
            let error = result.expect_err(&format!("attempt {at} went through"));
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{at}");
        }
    }

    // It is the lock that refuses: the same user reads an ordinary file.
    let ordinary = scratch("ordinary");
    std::fs::write(&ordinary, "x").unwrap();
    assert_eq!(
        as_an_ordinary_user(|| std::fs::read(&ordinary)).unwrap(),
        b"x"
    );
    std::fs::remove_file(&ordinary).unwrap();
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
#[ignore = "needs administrator rights"]
fn a_link_is_not_followed() {
    as_the_setup();
    let real = scratch("real");
    mapping::secure_directory(&real).unwrap();
    let link = scratch("link");
    std::os::windows::fs::symlink_dir(&real, &link).unwrap();
    assert_refused(mapping::secure_directory(&link), "is a link");

    // A link where the block should be: neither read nor written through.
    let target = real.join("target.bin");
    std::fs::write(&target, [0xAB_u8; 600]).unwrap();
    let block = real.join("shared.bin");
    std::os::windows::fs::symlink_file(&target, &block).unwrap();
    assert_refused(mapping::verify_file(&block), "is a link");
    assert_refused(mapping::open(&block), "is a link");
    assert_refused(mapping::open_or_create(&block, &control()), "is a link");
    assert_refused(mapping::open_private(&block), "is a link");
    assert_eq!(std::fs::read(&target).unwrap(), [0xAB_u8; 600]);

    std::fs::remove_dir(&link).unwrap();
    std::fs::remove_dir_all(&real).unwrap();
}

/// The integrity label of a file, the way Windows writes it as text.
fn label(path: &Path) -> String {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let mut text = PWSTR::null();
    // SAFETY: the path is valid for the call. Descriptor and text are
    // allocated by Windows, copied, and freed the way it asks for.
    unsafe {
        GetNamedSecurityInfoW(
            &HSTRING::from(path),
            SE_FILE_OBJECT,
            LABEL_SECURITY_INFORMATION,
            None,
            None,
            None,
            None,
            &mut descriptor,
        )
        .ok()
        .unwrap();
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            LABEL_SECURITY_INFORMATION,
            &mut text,
            None,
        )
        .unwrap();
        let label = text.to_string().unwrap();
        LocalFree(Some(HLOCAL(text.0.cast())));
        LocalFree(Some(HLOCAL(descriptor.0)));
        label
    }
}

#[test]
#[ignore = "needs administrator rights"]
fn the_block_of_an_elevated_setup_is_labelled_for_ordinary_programs() {
    as_the_setup();
    let directory = scratch("block");
    mapping::secure_directory(&directory).unwrap();
    // Created by the setup, and found by it with the access the directory
    // hands down, which is only to read.
    for found in [false, true] {
        let path = directory.join(format!("shared-{found}.bin"));
        if found {
            std::fs::write(&path, "").unwrap();
        }
        let mapped = mapping::open_or_create(&path, &control()).unwrap();
        assert!(label(&path).contains("(ML;;NW;;;ME)"), "{}", label(&path));
        assert_eq!(mapped.block().read_control().unwrap().1, control());
    }
    // Nothing holds the files any more.
    std::fs::remove_dir_all(&directory).unwrap();
}
