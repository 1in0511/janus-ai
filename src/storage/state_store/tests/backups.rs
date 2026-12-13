//! The daily copy of the database: one a day, readable on its own, kept to the newest
//! few, and never in the way of a save.
use super::*;

fn backups(store: &Store) -> std::path::PathBuf {
    store.path.with_file_name("backups")
}

#[test]
fn a_days_copy_of_the_database_opens_with_its_chats() {
    let store = store();
    let state = fixture();
    store.save(&state).unwrap();
    store.back_up();
    // A save waits for the copy instead of meeting it at the database.
    assert!(!store.save_background(&state));
    store.load().unwrap();

    let copy = backups(&store).join(format!("state-{}.sqlite3", crate::domain::date::today()));
    assert_state(&Store::new(copy.clone()).load().unwrap(), &state);
    assert!(!copy.with_extension("partial").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&copy).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(backups(&store)).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    // A second start on the same day keeps the first copy.
    let mut later = fixture();
    later.chats[0].draft = "后来的草稿".into();
    store.save(&later).unwrap();
    store.back_up();
    store.load().unwrap();
    assert_state(&Store::new(copy).load().unwrap(), &state);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn only_the_newest_copies_are_kept() {
    let store = store();
    store.save(&fixture()).unwrap();
    fs::create_dir_all(backups(&store)).unwrap();
    for day in 1..=4 {
        fs::write(
            backups(&store).join(format!("state-2020-01-0{day}.sqlite3")),
            b"old",
        )
        .unwrap();
    }
    fs::write(backups(&store).join("notes.txt"), b"mine").unwrap();
    fs::write(backups(&store).join("state-2020-01-05.partial"), b"cut").unwrap();
    store.back_up();
    store.load().unwrap();

    let mut kept: Vec<_> = fs::read_dir(backups(&store))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    kept.sort();
    assert_eq!(
        kept,
        [
            "notes.txt".to_string(),
            "state-2020-01-03.sqlite3".into(),
            "state-2020-01-04.sqlite3".into(),
            format!("state-{}.sqlite3", crate::domain::date::today()),
        ]
    );
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn nothing_is_copied_before_there_is_a_database() {
    let store = store();
    store.back_up();
    assert!(!store.is_saving());
    assert!(!backups(&store).exists());
}
