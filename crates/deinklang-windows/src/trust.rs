//! Whether what is found under `%ProgramData%\Deinklang` is what the setup
//! put there.
//!
//! On an ordinary Windows every user may create a directory under
//! `%ProgramData%`. Whoever creates ours before the setup does owns it,
//! and with it everything the setup would then keep there: the backup,
//! which `uninstall` follows with administrator rights, the log, and the
//! shared block the audio engine maps. So a directory or file that is
//! already there is only used if an administrator or the system made it,
//! and if it is the thing itself and not a link to somewhere else.
//!
//! This module is the judgement, which runs and is tested everywhere.
//! Looking at the disk is `crate::mapping`.

use std::fmt;

/// Who a file or directory belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    /// The group of administrators, which is the owner of what a program
    /// with administrator rights creates.
    Administrators,
    /// The system account.
    System,
    /// Anybody else.
    Other,
}

/// What is at a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub directory: bool,
    /// A reparse point: a junction, a symbolic link or the like, which
    /// stands for something somewhere else.
    pub reparse_point: bool,
    pub owner: Owner,
}

/// What has to be at a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expected {
    Directory,
    File,
}

/// Why what was found is not used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    ReparsePoint,
    NotADirectory,
    NotAFile,
    ForeignOwner,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ReparsePoint => "is a link to somewhere else (a reparse point)",
            Self::NotADirectory => "is a file where a directory has to be",
            Self::NotAFile => "is a directory where a file has to be",
            Self::ForeignOwner => {
                "belongs to neither the administrators nor the system: somebody without \
                 administrator rights put it there"
            }
        })
    }
}

impl std::error::Error for Refusal {}

/// Decides whether to use what was found where `expected` has to be.
pub fn judge(expected: Expected, found: &Found) -> Result<(), Refusal> {
    // First, because a link to a directory counts as a directory too.
    if found.reparse_point {
        return Err(Refusal::ReparsePoint);
    }
    match expected {
        Expected::Directory if !found.directory => return Err(Refusal::NotADirectory),
        Expected::File if found.directory => return Err(Refusal::NotAFile),
        _ => {}
    }
    match found.owner {
        Owner::Administrators | Owner::System => Ok(()),
        Owner::Other => Err(Refusal::ForeignOwner),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIRECTORY: Found = Found {
        directory: true,
        reparse_point: false,
        owner: Owner::Administrators,
    };
    const FILE: Found = Found {
        directory: false,
        ..DIRECTORY
    };

    #[test]
    fn what_an_administrator_or_the_system_made_is_used() {
        for owner in [Owner::Administrators, Owner::System] {
            assert_eq!(
                judge(Expected::Directory, &Found { owner, ..DIRECTORY }),
                Ok(())
            );
            assert_eq!(judge(Expected::File, &Found { owner, ..FILE }), Ok(()));
        }
    }

    #[test]
    fn what_somebody_else_made_is_not() {
        let theirs = |found: Found| Found {
            owner: Owner::Other,
            ..found
        };
        assert_eq!(
            judge(Expected::Directory, &theirs(DIRECTORY)),
            Err(Refusal::ForeignOwner)
        );
        assert_eq!(
            judge(Expected::File, &theirs(FILE)),
            Err(Refusal::ForeignOwner)
        );
    }

    #[test]
    fn a_link_is_never_followed_whoever_made_it() {
        for found in [DIRECTORY, FILE] {
            let link = Found {
                reparse_point: true,
                ..found
            };
            for expected in [Expected::Directory, Expected::File] {
                assert_eq!(judge(expected, &link), Err(Refusal::ReparsePoint));
            }
        }
    }

    #[test]
    fn a_file_is_no_directory_and_a_directory_no_file() {
        assert_eq!(
            judge(Expected::Directory, &FILE),
            Err(Refusal::NotADirectory)
        );
        assert_eq!(judge(Expected::File, &DIRECTORY), Err(Refusal::NotAFile));
    }

    #[test]
    fn a_refusal_says_what_is_wrong() {
        for (refusal, part) in [
            (Refusal::ReparsePoint, "a link to somewhere else"),
            (Refusal::NotADirectory, "a file where a directory"),
            (Refusal::NotAFile, "a directory where a file"),
            (Refusal::ForeignOwner, "without administrator rights"),
        ] {
            assert!(refusal.to_string().contains(part), "{refusal}");
        }
    }
}
