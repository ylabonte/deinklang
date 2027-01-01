//! The Windows registry as far as the setup needs it, behind a trait: what
//! to write where is decided and tested against a registry in memory, and
//! only `crate::win::registry` touches the real one.

use std::io;

// Value types, from `winnt.h`.
pub const REG_SZ: u32 = 1;
pub const REG_EXPAND_SZ: u32 = 2;
pub const REG_BINARY: u32 = 3;
pub const REG_DWORD: u32 = 4;
pub const REG_MULTI_SZ: u32 = 7;

/// A registry value exactly as it is stored: its type and its bytes. Kept
/// raw so that a backup restores what was there bit for bit, whatever type
/// a driver chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Value {
    pub kind: u32,
    pub data: Vec<u8>,
}

fn wide(text: &str) -> impl Iterator<Item = u8> + '_ {
    text.encode_utf16().flat_map(u16::to_le_bytes)
}

fn text(bytes: &[u8]) -> String {
    // An odd byte at the end is not part of any character.
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    String::from_utf16_lossy(&units)
}

impl Value {
    /// `REG_SZ`: UTF-16 with a terminating zero.
    pub fn string(value: &str) -> Self {
        Self {
            kind: REG_SZ,
            data: wide(value).chain([0, 0]).collect(),
        }
    }

    /// `REG_MULTI_SZ`: each string terminated by a zero, the list by one
    /// more.
    pub fn strings(values: &[&str]) -> Self {
        Self {
            kind: REG_MULTI_SZ,
            data: values
                .iter()
                .flat_map(|value| wide(value).chain([0, 0]))
                .chain([0, 0])
                .collect(),
        }
    }

    /// `REG_DWORD`: four bytes, little-endian.
    pub fn dword(value: u32) -> Self {
        Self {
            kind: REG_DWORD,
            data: value.to_le_bytes().to_vec(),
        }
    }

    /// The text of a string value, up to its terminator if it has one.
    pub fn as_string(&self) -> Option<String> {
        if self.kind != REG_SZ && self.kind != REG_EXPAND_SZ {
            return None;
        }
        let text = text(&self.data);
        Some(text.split('\0').next().unwrap_or_default().to_owned())
    }

    /// The entries of a string list.
    pub fn as_strings(&self) -> Option<Vec<String>> {
        if self.kind != REG_MULTI_SZ {
            return None;
        }
        Some(
            text(&self.data)
                .split('\0')
                .filter(|entry| !entry.is_empty())
                .map(str::to_owned)
                .collect(),
        )
    }

    pub fn as_dword(&self) -> Option<u32> {
        if self.kind != REG_DWORD {
            return None;
        }
        Some(u32::from_le_bytes(self.data.as_slice().try_into().ok()?))
    }
}

/// The part of the registry below `HKEY_LOCAL_MACHINE`, in the 64-bit view.
/// Keys are paths from there, with backslashes. Names of keys and values
/// do not distinguish upper and lower case, as in Windows.
pub trait Registry {
    fn key_exists(&self, key: &str) -> io::Result<bool>;

    /// The names of the keys directly below `key`; none if it is missing.
    fn subkeys(&self, key: &str) -> io::Result<Vec<String>>;

    /// All values of `key`; none if it is missing.
    fn values(&self, key: &str) -> io::Result<Vec<(String, Value)>>;

    fn get(&self, key: &str, name: &str) -> io::Result<Option<Value>>;

    /// Writes a value. The key has to exist.
    fn set(&mut self, key: &str, name: &str, value: &Value) -> io::Result<()>;

    /// Removes a value; one that is not there is not an error.
    fn delete_value(&mut self, key: &str, name: &str) -> io::Result<()>;

    /// Creates a key and the keys above it; one that is there is left alone.
    fn create_key(&mut self, key: &str) -> io::Result<()>;

    /// Removes a key with everything in and below it; one that is not there
    /// is not an error.
    fn delete_key(&mut self, key: &str) -> io::Result<()>;

    /// Waits until every change made so far is on the disk. Windows writes
    /// them there some time later on its own; if the power fails before
    /// that, they never were.
    fn flush(&mut self) -> io::Result<()>;
}

/// Whether two names of keys or values are the same to Windows.
pub fn same_name(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

#[cfg(test)]
pub(crate) mod memory {
    //! A registry in memory that behaves like the real one where the setup
    //! depends on it: names without case, values only in keys that exist,
    //! and writes that can be refused.

    use std::collections::BTreeMap;

    use super::*;

    #[derive(Clone, Debug, Default, PartialEq)]
    pub struct MemoryRegistry {
        /// By lower-case path: the values, with their names as written.
        keys: BTreeMap<String, Vec<(String, Value)>>,
        /// Writes to keys whose path contains one of these are refused.
        pub refuse: Vec<String>,
        /// Every write that went through, in order.
        pub writes: Vec<String>,
        /// What is on the disk, once anything was flushed.
        disk: Option<BTreeMap<String, Vec<(String, Value)>>>,
    }

    impl MemoryRegistry {
        /// A registry that holds `key` (and the keys above it) with the
        /// given values.
        pub fn with(mut self, key: &str, values: &[(&str, Value)]) -> Self {
            self.insert_with_parents(key);
            self.keys.insert(
                key.to_ascii_lowercase(),
                values
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), value.clone()))
                    .collect(),
            );
            self
        }

        fn insert_with_parents(&mut self, key: &str) {
            let path = key.to_ascii_lowercase();
            let mut end = 0;
            while let Some(next) = path[end..].find('\\').map(|at| end + at) {
                self.keys.entry(path[..next].to_owned()).or_default();
                end = next + 1;
            }
            self.keys.entry(path).or_default();
        }

        /// What the registry holds, for comparing two of them: without the
        /// record of writes, and with the values of each key in one order
        /// (the real registry has none).
        pub fn contents(&self) -> Self {
            let mut keys = self.keys.clone();
            for values in keys.values_mut() {
                values.sort_by_key(|(name, _)| name.to_ascii_lowercase());
            }
            Self {
                keys,
                ..Self::default()
            }
        }

        /// The power fails: what was not flushed never was.
        pub fn lose_power(&mut self) {
            self.keys = self.disk.clone().expect("flushed at least once");
        }

        fn check(&self, what: &str, key: &str) -> io::Result<()> {
            let path = key.to_ascii_lowercase();
            if self
                .refuse
                .iter()
                .any(|part| path.contains(&part.to_ascii_lowercase()))
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("{what} {key}: access denied"),
                ));
            }
            Ok(())
        }
    }

    impl Registry for MemoryRegistry {
        fn key_exists(&self, key: &str) -> io::Result<bool> {
            Ok(self.keys.contains_key(&key.to_ascii_lowercase()))
        }

        fn subkeys(&self, key: &str) -> io::Result<Vec<String>> {
            let prefix = format!("{}\\", key.to_ascii_lowercase());
            let mut names: Vec<String> = self
                .keys
                .keys()
                .filter_map(|path| path.strip_prefix(&prefix))
                .map(|rest| rest.split('\\').next().unwrap_or_default().to_owned())
                .collect();
            names.dedup();
            Ok(names)
        }

        fn values(&self, key: &str) -> io::Result<Vec<(String, Value)>> {
            Ok(self
                .keys
                .get(&key.to_ascii_lowercase())
                .cloned()
                .unwrap_or_default())
        }

        fn get(&self, key: &str, name: &str) -> io::Result<Option<Value>> {
            Ok(self
                .values(key)?
                .into_iter()
                .find(|(existing, _)| same_name(existing, name))
                .map(|(_, value)| value))
        }

        fn set(&mut self, key: &str, name: &str, value: &Value) -> io::Result<()> {
            self.check("set", key)?;
            let values = self
                .keys
                .get_mut(&key.to_ascii_lowercase())
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no key {key}")))?;
            match values
                .iter_mut()
                .find(|(existing, _)| same_name(existing, name))
            {
                Some((_, existing)) => *existing = value.clone(),
                None => values.push((name.to_owned(), value.clone())),
            }
            self.writes.push(format!("set {key}"));
            Ok(())
        }

        fn delete_value(&mut self, key: &str, name: &str) -> io::Result<()> {
            self.check("delete value", key)?;
            if let Some(values) = self.keys.get_mut(&key.to_ascii_lowercase()) {
                values.retain(|(existing, _)| !same_name(existing, name));
            }
            self.writes.push(format!("delete value {key}"));
            Ok(())
        }

        fn create_key(&mut self, key: &str) -> io::Result<()> {
            self.check("create", key)?;
            self.insert_with_parents(key);
            self.writes.push(format!("create {key}"));
            Ok(())
        }

        fn delete_key(&mut self, key: &str) -> io::Result<()> {
            self.check("delete", key)?;
            let path = key.to_ascii_lowercase();
            let below = format!("{path}\\");
            self.keys
                .retain(|existing, _| *existing != path && !existing.starts_with(&below));
            self.writes.push(format!("delete {key}"));
            Ok(())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.check("flush", crate::names::HIVE)?;
            self.disk = Some(self.keys.clone());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::memory::MemoryRegistry;
    use super::*;

    #[test]
    fn values_are_stored_the_way_windows_stores_them() {
        // "{A}" as UTF-16 with its terminator.
        assert_eq!(
            Value::string("{A}"),
            Value {
                kind: 1,
                data: vec![b'{', 0, b'A', 0, b'}', 0, 0, 0],
            }
        );
        assert_eq!(
            Value::strings(&["a", "b"]),
            Value {
                kind: 7,
                data: vec![b'a', 0, 0, 0, b'b', 0, 0, 0, 0, 0],
            }
        );
        assert_eq!(Value::strings(&[]).data, [0, 0]);
        assert_eq!(
            Value::dword(1),
            Value {
                kind: 4,
                data: vec![1, 0, 0, 0],
            }
        );
    }

    #[test]
    fn values_read_back_as_what_they_are() {
        assert_eq!(Value::string("äö").as_string().as_deref(), Some("äö"));
        assert_eq!(
            Value::strings(&["one", "two"]).as_strings(),
            Some(vec!["one".to_owned(), "two".to_owned()])
        );
        assert_eq!(Value::dword(0xDEAD_BEEF).as_dword(), Some(0xDEAD_BEEF));

        // Drivers write strings without a terminator, and with an odd byte.
        let bare = Value {
            kind: REG_SZ,
            data: vec![b'x', 0, b'y', 0, 7],
        };
        assert_eq!(bare.as_string().as_deref(), Some("xy"));
        let expandable = Value {
            kind: REG_EXPAND_SZ,
            ..Value::string("%x%")
        };
        assert_eq!(expandable.as_string().as_deref(), Some("%x%"));

        // Nothing is read as something it is not.
        assert_eq!(Value::dword(1).as_string(), None);
        assert_eq!(Value::string("a").as_strings(), None);
        assert_eq!(Value::string("a").as_dword(), None);
        let short = Value {
            kind: REG_DWORD,
            data: vec![1, 0],
        };
        assert_eq!(short.as_dword(), None);
    }

    #[test]
    fn the_registry_in_memory_ignores_case_like_the_real_one() {
        let mut registry = MemoryRegistry::default();
        registry.create_key(r"SOFTWARE\Some\Key").unwrap();
        assert!(registry.key_exists(r"software\SOME").unwrap());
        assert_eq!(registry.subkeys("SOFTWARE").unwrap(), ["some"]);

        registry
            .set(r"software\some\key", "{ABC},5", &Value::dword(1))
            .unwrap();
        registry
            .set(r"SOFTWARE\Some\Key", "{abc},5", &Value::dword(2))
            .unwrap();
        assert_eq!(
            registry.values(r"SOFTWARE\Some\Key").unwrap(),
            [("{ABC},5".to_owned(), Value::dword(2))]
        );
        assert_eq!(
            registry.get(r"SOFTWARE\Some\Key", "{Abc},5").unwrap(),
            Some(Value::dword(2))
        );

        registry
            .delete_value(r"SOFTWARE\Some\Key", "{aBC},5")
            .unwrap();
        assert_eq!(registry.get(r"SOFTWARE\Some\Key", "{abc},5").unwrap(), None);
        // Deleting what is not there is fine.
        registry.delete_value(r"SOFTWARE\Nothing", "x").unwrap();
        registry.delete_key(r"SOFTWARE\Nothing").unwrap();

        registry.create_key(r"SOFTWARE\Something").unwrap();
        registry.delete_key(r"SOFTWARE\Some").unwrap();
        assert!(!registry.key_exists(r"SOFTWARE\Some\Key").unwrap());
        assert!(registry.key_exists(r"SOFTWARE\Something").unwrap());
        assert!(registry.subkeys(r"SOFTWARE\Missing").unwrap().is_empty());
        assert!(registry.values(r"SOFTWARE\Missing").unwrap().is_empty());
    }

    #[test]
    fn the_registry_in_memory_forgets_what_was_not_flushed() {
        let mut registry = MemoryRegistry::default().with("A", &[("x", Value::dword(1))]);
        registry.flush().unwrap();
        registry.set("A", "x", &Value::dword(2)).unwrap();
        registry.lose_power();
        assert_eq!(registry.get("A", "x").unwrap(), Some(Value::dword(1)));
        registry.set("A", "x", &Value::dword(2)).unwrap();
        registry.flush().unwrap();
        registry.lose_power();
        assert_eq!(registry.get("A", "x").unwrap(), Some(Value::dword(2)));
    }

    #[test]
    fn the_registry_in_memory_refuses_what_the_real_one_would() {
        let mut registry = MemoryRegistry::default();
        let missing = registry.set("SOFTWARE\\Missing", "x", &Value::dword(1));
        assert_eq!(missing.unwrap_err().kind(), io::ErrorKind::NotFound);

        registry.create_key("SOFTWARE\\Locked").unwrap();
        registry.refuse.push("locked".to_owned());
        for refused in [
            registry.set("SOFTWARE\\Locked", "x", &Value::dword(1)),
            registry.delete_value("SOFTWARE\\Locked", "x"),
            registry.create_key("SOFTWARE\\Locked\\Below"),
            registry.delete_key("SOFTWARE\\Locked"),
        ] {
            assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        }
        assert_eq!(registry.writes, ["create SOFTWARE\\Locked"]);
        assert_eq!(
            registry.contents(),
            MemoryRegistry::default()
                .with("SOFTWARE", &[])
                .with("SOFTWARE\\Locked", &[])
        );
    }
}
