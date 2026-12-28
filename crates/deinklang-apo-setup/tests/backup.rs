//! The backup file the way the program itself writes it: waiting until it
//! is on the disk, which the crate's own tests leave out for their number.

use deinklang_apo_setup::journal::{Journal, files};

#[test]
fn a_backup_and_its_copy_are_written_and_read_back() {
    let directory =
        std::env::temp_dir().join(format!("deinklang-backup-test-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let file = directory.join("backup.toml");
    let endpoint = "{0.0.1.00000000}.{6b4e9d1c-0001-4a5b-8c7d-112233445566}";
    let mut journal = Journal::create(&file, endpoint, "Mic", None).unwrap();
    // Written over as well, which is a replacement of both.
    journal.save().unwrap();
    assert_eq!(
        Journal::load(&file).unwrap().unwrap().backup,
        journal.backup
    );
    let [main, copy, next] = files(&file);
    assert_eq!(std::fs::read(main).unwrap(), std::fs::read(copy).unwrap());
    assert!(!next.exists());
    std::fs::remove_dir_all(&directory).unwrap();
}
