//! The real registry behind [`Registry`].
//!
//! The keys of a microphone belong to the system: an administrator may
//! read them but not write them. Other installers take ownership of the
//! keys or add themselves to the access lists, and leave it at that. This
//! one asks for the key the way a backup program does instead: with the
//! backup and restore privileges switched on, `RegCreateKeyExW` with
//! `REG_OPTION_BACKUP_RESTORE` opens or creates a key whatever its access
//! list says, and neither the list nor the owner is touched. (Learn,
//! "RegCreateKeyExW": with the option, the access asked for is ignored and
//! the handle gets read access for the backup privilege and write and
//! delete access for the restore privilege. Somike, MIT, installs this
//! way.) A key created like that inherits its access list from the key
//! above it, as the keys Windows makes there do.
//!
//! The plain way is tried first, so that reading works without any
//! privilege, as `list` and `status` need it.

use std::io;

use windows::Wdk::System::Registry::NtDeleteKey;
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS,
    ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, HANDLE, WIN32_ERROR,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE, KEY_READ, KEY_SET_VALUE,
    KEY_WOW64_64KEY, REG_CREATE_KEY_DISPOSITION, REG_CREATED_NEW_KEY, REG_OPEN_CREATE_OPTIONS,
    REG_OPTION_BACKUP_RESTORE, REG_OPTION_NON_VOLATILE, REG_SAM_FLAGS, REG_VALUE_TYPE, RegCloseKey,
    RegCreateKeyExW, RegDeleteValueW, RegEnumKeyExW, RegEnumValueW, RegFlushKey, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

use crate::names;
use crate::registry::{Registry, Value};

/// `DELETE` of `winnt.h`: the right to delete the object.
const DELETE: REG_SAM_FLAGS = REG_SAM_FLAGS(0x0001_0000);

/// The longest name of a key (255) or of a value (16 383), with the
/// terminator (Learn, "Registry element size limits").
const KEY_NAME: usize = 256;
const VALUE_NAME: usize = 16_384;

/// The registry below one of its roots, in the 64-bit view.
pub struct WindowsRegistry(HKEY);

impl WindowsRegistry {
    /// `HKEY_LOCAL_MACHINE`, where everything the setup deals with is.
    pub fn machine() -> Self {
        Self(HKEY_LOCAL_MACHINE)
    }
}

/// An open key, closed when dropped.
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle is open and not used after this. There is
        // nothing to do about a failure to close.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn failed(code: WIN32_ERROR) -> io::Error {
    io::Error::from_raw_os_error(code.0 as i32)
}

fn missing(code: WIN32_ERROR) -> bool {
    code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND
}

/// Creates a key, or opens the one that is there; says which.
fn create(
    root: HKEY,
    name: &HSTRING,
    options: REG_OPEN_CREATE_OPTIONS,
) -> Result<(Key, bool), WIN32_ERROR> {
    let mut key = HKEY::default();
    let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
    // SAFETY: the name and the two places for results are valid for the
    // duration of the call.
    let code = unsafe {
        RegCreateKeyExW(
            root,
            name,
            None,
            PCWSTR::null(),
            options,
            KEY_QUERY_VALUE | KEY_WOW64_64KEY,
            None,
            &mut key,
            Some(&mut disposition),
        )
    };
    if code == ERROR_SUCCESS {
        Ok((Key(key), disposition == REG_CREATED_NEW_KEY))
    } else {
        Err(code)
    }
}

/// Deletes the key behind a handle that carries the right to. (`ZwDeleteKey`
/// in the driver kit's documentation. The Win32 functions delete by name,
/// which checks the access list again and so fails where the handle came
/// from the restore privilege.)
fn delete(key: &Key) -> io::Result<()> {
    // SAFETY: the handle is open.
    let status = unsafe { NtDeleteKey(HANDLE(key.0.0)) };
    status.ok().map_err(io::Error::from)
}

/// Opens a key that exists; `None` if it does not.
fn open(root: HKEY, path: &str, access: REG_SAM_FLAGS) -> io::Result<Option<Key>> {
    let name = HSTRING::from(path);
    let mut key = HKEY::default();
    // SAFETY: the name and the place for the handle are valid for the
    // duration of the call.
    let code = unsafe { RegOpenKeyExW(root, &name, None, access | KEY_WOW64_64KEY, &mut key) };
    if code == ERROR_SUCCESS {
        return Ok(Some(Key(key)));
    }
    if missing(code) {
        return Ok(None);
    }
    if code != ERROR_ACCESS_DENIED {
        return Err(failed(code));
    }
    // The key is there and its access list says no: as a backup program.
    // Without the privileges this fails as well, and the first refusal is
    // the one to report.
    let Ok((key, created)) = create(root, &name, REG_OPTION_BACKUP_RESTORE) else {
        return Err(failed(code));
    };
    if created {
        // It went away in between; opening must not bring it back.
        delete(&key)?;
        return Ok(None);
    }
    Ok(Some(key))
}

fn subkeys_of(key: &Key) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    let mut buffer = [0_u16; KEY_NAME];
    for index in 0.. {
        let mut length = buffer.len() as u32;
        // SAFETY: the buffer is as long as `length` says.
        let code = unsafe {
            RegEnumKeyExW(
                key.0,
                index,
                Some(PWSTR(buffer.as_mut_ptr())),
                &mut length,
                None,
                None,
                None,
                None,
            )
        };
        if code == ERROR_NO_MORE_ITEMS {
            break;
        }
        if code != ERROR_SUCCESS {
            return Err(failed(code));
        }
        names.push(String::from_utf16_lossy(&buffer[..length as usize]));
    }
    Ok(names)
}

fn value_of(key: &Key, name: &str) -> io::Result<Option<Value>> {
    let name = HSTRING::from(name);
    // The size can change between asking for it and reading.
    loop {
        let mut kind = REG_VALUE_TYPE::default();
        let mut size = 0_u32;
        // SAFETY: the places for type and size are valid; no data is
        // asked for.
        let code =
            unsafe { RegQueryValueExW(key.0, &name, None, Some(&mut kind), None, Some(&mut size)) };
        if missing(code) {
            return Ok(None);
        }
        if code != ERROR_SUCCESS {
            return Err(failed(code));
        }
        let mut data = vec![0_u8; size as usize];
        // SAFETY: the buffer is as long as `size` says.
        let code = unsafe {
            RegQueryValueExW(
                key.0,
                &name,
                None,
                Some(&mut kind),
                Some(data.as_mut_ptr()),
                Some(&mut size),
            )
        };
        if code == ERROR_MORE_DATA {
            continue;
        }
        if missing(code) {
            return Ok(None);
        }
        if code != ERROR_SUCCESS {
            return Err(failed(code));
        }
        data.truncate(size as usize);
        return Ok(Some(Value { kind: kind.0, data }));
    }
}

fn no_such_key(path: &str) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("no key {path}"))
}

impl Registry for WindowsRegistry {
    fn key_exists(&self, key: &str) -> io::Result<bool> {
        Ok(open(self.0, key, KEY_QUERY_VALUE)?.is_some())
    }

    fn subkeys(&self, key: &str) -> io::Result<Vec<String>> {
        match open(self.0, key, KEY_READ)? {
            Some(key) => subkeys_of(&key),
            None => Ok(Vec::new()),
        }
    }

    fn values(&self, key: &str) -> io::Result<Vec<(String, Value)>> {
        let Some(key) = open(self.0, key, KEY_READ)? else {
            return Ok(Vec::new());
        };
        let mut names = Vec::new();
        let mut buffer = vec![0_u16; VALUE_NAME];
        for index in 0.. {
            let mut length = buffer.len() as u32;
            // SAFETY: the buffer is as long as `length` says; neither type
            // nor data is asked for.
            let code = unsafe {
                RegEnumValueW(
                    key.0,
                    index,
                    Some(PWSTR(buffer.as_mut_ptr())),
                    &mut length,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if code == ERROR_NO_MORE_ITEMS {
                break;
            }
            if code != ERROR_SUCCESS {
                return Err(failed(code));
            }
            names.push(String::from_utf16_lossy(&buffer[..length as usize]));
        }
        let mut values = Vec::new();
        for name in names {
            if let Some(value) = value_of(&key, &name)? {
                values.push((name, value));
            }
        }
        Ok(values)
    }

    fn get(&self, key: &str, name: &str) -> io::Result<Option<Value>> {
        match open(self.0, key, KEY_QUERY_VALUE)? {
            Some(key) => value_of(&key, name),
            None => Ok(None),
        }
    }

    fn set(&mut self, key: &str, name: &str, value: &Value) -> io::Result<()> {
        let key = open(self.0, key, KEY_SET_VALUE)?.ok_or_else(|| no_such_key(key))?;
        // A value without data is written with no pointer at all: the
        // one an empty slice has points nowhere.
        let data = (!value.data.is_empty()).then_some(value.data.as_slice());
        // SAFETY: name and data are valid for the duration of the call.
        let code = unsafe {
            RegSetValueExW(
                key.0,
                &HSTRING::from(name),
                None,
                REG_VALUE_TYPE(value.kind),
                data,
            )
        };
        if code == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(failed(code))
        }
    }

    fn delete_value(&mut self, key: &str, name: &str) -> io::Result<()> {
        let Some(key) = open(self.0, key, KEY_SET_VALUE)? else {
            return Ok(());
        };
        // SAFETY: the name is valid for the duration of the call.
        let code = unsafe { RegDeleteValueW(key.0, &HSTRING::from(name)) };
        if code == ERROR_SUCCESS || missing(code) {
            Ok(())
        } else {
            Err(failed(code))
        }
    }

    fn create_key(&mut self, key: &str) -> io::Result<()> {
        let name = HSTRING::from(key);
        match create(self.0, &name, REG_OPTION_NON_VOLATILE) {
            Ok(_) => Ok(()),
            Err(ERROR_ACCESS_DENIED) => create(self.0, &name, REG_OPTION_BACKUP_RESTORE)
                .map(|_| ())
                .map_err(failed),
            Err(code) => Err(failed(code)),
        }
    }

    fn delete_key(&mut self, key: &str) -> io::Result<()> {
        let access = DELETE | KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE;
        let Some(open_key) = open(self.0, key, access)? else {
            return Ok(());
        };
        // A key with keys below it cannot be deleted.
        for name in subkeys_of(&open_key)? {
            self.delete_key(&format!("{key}\\{name}"))?;
        }
        delete(&open_key)
    }

    /// Learn, "RegFlushKey": the hive the key is in is written to the disk
    /// before the call returns. That is slow, and meant for a program that
    /// has to know that a change is there before it goes on, as this one.
    fn flush(&mut self) -> io::Result<()> {
        let hive =
            open(self.0, names::HIVE, KEY_QUERY_VALUE)?.ok_or_else(|| no_such_key(names::HIVE))?;
        // SAFETY: the handle is open and may query values, as is asked for.
        let code = unsafe { RegFlushKey(hive.0) };
        if code == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(failed(code))
        }
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;

    use super::*;
    use crate::registry::{REG_DWORD, REG_MULTI_SZ, REG_SZ};

    /// A key of the test's own in the user's part of the registry, which
    /// needs no rights; removed when dropped.
    struct Scratch(WindowsRegistry, String);

    impl Scratch {
        fn new(name: &str) -> Self {
            let key = format!("Software\\Deinklang-test-{}-{name}", std::process::id());
            let mut registry = WindowsRegistry(HKEY_CURRENT_USER);
            registry.delete_key(&key).unwrap();
            Self(registry, key)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = self.0.delete_key(&self.1);
        }
    }

    #[test]
    fn values_come_back_as_they_were_written() {
        let Scratch(registry, key) = &mut Scratch::new("values");
        assert!(!registry.key_exists(key).unwrap());
        assert_eq!(registry.get(key, "Text").unwrap(), None);
        assert!(registry.values(key).unwrap().is_empty());
        let refused = registry.set(key, "Text", &Value::string("x")).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::NotFound);

        registry.create_key(key).unwrap();
        registry.create_key(key).unwrap();
        assert!(registry.key_exists(key).unwrap());
        let written = [
            ("", Value::string("the default value")),
            (
                "Text",
                Value::string("{00FC2DDE-A6EB-4EA6-AD32-98820846177C}"),
            ),
            ("List", Value::strings(&["one", "two"])),
            ("Number", Value::dword(0xFFFF_FFFF)),
            (
                "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7",
                Value {
                    kind: 3,
                    data: vec![1, 2, 3, 4, 5],
                },
            ),
            (
                "Empty",
                Value {
                    kind: REG_SZ,
                    data: Vec::new(),
                },
            ),
        ];
        for (name, value) in &written {
            registry.set(key, name, value).unwrap();
        }
        registry.flush().unwrap();
        for (name, value) in &written {
            assert_eq!(
                registry.get(key, name).unwrap().as_ref(),
                Some(value),
                "{name}"
            );
        }
        // Names do not distinguish case.
        assert_eq!(
            registry
                .get(&key.to_uppercase(), "NUMBER")
                .unwrap()
                .unwrap()
                .kind,
            REG_DWORD
        );
        let mut read = registry.values(key).unwrap();
        read.sort_by(|a, b| a.0.cmp(&b.0));
        let mut expected: Vec<_> = written
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect();
        expected.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(read, expected);

        // Overwriting changes type and size.
        registry
            .set(key, "Number", &Value::strings(&["now a list"]))
            .unwrap();
        assert_eq!(
            registry.get(key, "Number").unwrap().unwrap().kind,
            REG_MULTI_SZ
        );

        registry.delete_value(key, "Text").unwrap();
        registry.delete_value(key, "Text").unwrap();
        assert_eq!(registry.get(key, "Text").unwrap(), None);
        assert_eq!(registry.values(key).unwrap().len(), written.len() - 1);
    }

    #[test]
    fn keys_are_created_with_their_parents_and_deleted_with_their_children() {
        let Scratch(registry, key) = &mut Scratch::new("keys");
        let deep = format!("{key}\\One\\Two");
        registry.create_key(&deep).unwrap();
        registry.create_key(&format!("{key}\\Other")).unwrap();
        registry.set(&deep, "Value", &Value::dword(1)).unwrap();
        let mut names = registry.subkeys(key).unwrap();
        names.sort();
        assert_eq!(names, ["One", "Other"]);
        assert_eq!(registry.subkeys(&deep).unwrap(), Vec::<String>::new());

        registry.delete_key(&format!("{key}\\One")).unwrap();
        assert!(!registry.key_exists(&deep).unwrap());
        assert_eq!(registry.subkeys(key).unwrap(), ["Other"]);
        registry.delete_key(key).unwrap();
        assert!(!registry.key_exists(key).unwrap());
        // What is not there needs no deleting.
        registry.delete_key(key).unwrap();
        registry.delete_value(key, "Value").unwrap();
        assert!(registry.subkeys(key).unwrap().is_empty());
    }

    #[test]
    fn the_microphones_of_the_machine_can_be_read_without_any_rights() {
        // Whatever the machine has: the key every endpoint lives under
        // can be asked for, and the answer is not an error.
        let registry = WindowsRegistry::machine();
        registry.subkeys(names::CAPTURE).unwrap();
        registry.get(names::AUDIO, names::SWITCH).unwrap();
    }
}
