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

#[test]
fn a_damaged_database_is_replaced_by_the_newest_copy_once_the_copy_opens() {
    let store = store();
    let state = fixture();
    store.save(&state).unwrap();
    store.back_up();
    store.load().unwrap();
    let damaged = backups(&store).join("state-2020-01-01.sqlite3");
    fs::write(&damaged, b"damaged too").unwrap();
    fs::File::options()
        .write(true)
        .open(&damaged)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_577_836_800))
        .unwrap();
    let latest = store.latest_backup().unwrap();
    assert_eq!(
        latest.file_name().unwrap().to_string_lossy(),
        format!("state-{}.sqlite3", crate::domain::date::today())
    );
    let garbage = b"no database here, only some text the disk left behind".repeat(40);
    fs::write(&store.path, &garbage).unwrap();
    assert!(store.load().is_err());

    // A copy that cannot be read either changes nothing.
    assert!(store.restore(&damaged).is_err());
    assert_eq!(fs::read(&store.path).unwrap(), garbage);
    assert!(!store.path.with_extension("restoring").exists());

    let aside = store.restore(&latest).unwrap();
    assert_eq!(fs::read(aside.join("state.sqlite3")).unwrap(), garbage);
    assert_state(&Store::new(store.path.clone()).load().unwrap(), &state);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&store.path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn a_newest_copy_damaged_too_gives_way_to_the_day_before() {
    let store = store();
    let state = fixture();
    store.save(&state).unwrap();
    store.back_up();
    store.load().unwrap();
    let dated = |name: &str, seconds: u64| {
        let path = backups(&store).join(name);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds))
            .unwrap();
        path
    };
    let older = backups(&store).join("state-2020-01-01.sqlite3");
    fs::rename(
        backups(&store).join(format!("state-{}.sqlite3", crate::domain::date::today())),
        &older,
    )
    .unwrap();
    dated("state-2020-01-01.sqlite3", 1_577_836_800);
    fs::write(
        backups(&store).join("state-2020-01-02.sqlite3"),
        b"damaged too",
    )
    .unwrap();
    let newest = dated("state-2020-01-02.sqlite3", 1_577_923_200);
    let garbage = b"no database here, only some text the disk left behind".repeat(40);
    fs::write(&store.path, &garbage).unwrap();
    assert_eq!(store.latest_backup().unwrap(), newest);

    assert_eq!(store.restore_latest().unwrap(), older);
    assert_state(&Store::new(store.path.clone()).load().unwrap(), &state);
    assert!(!store.path.with_extension("restoring").exists());

    // With no copy that opens, nothing changes.
    fs::write(&store.path, &garbage).unwrap();
    fs::write(&older, b"damaged as well").unwrap();
    assert!(store.restore_latest().is_err());
    assert_eq!(fs::read(&store.path).unwrap(), garbage);
    assert!(!store.path.with_extension("restoring").exists());
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn a_database_found_empty_beside_its_copies_is_not_read_as_a_fresh_start() {
    let store = store();
    let state = fixture();
    // An empty file with no copies is a first save cut short: no saved state yet.
    fs::create_dir_all(store.path.parent().unwrap()).unwrap();
    fs::write(&store.path, b"").unwrap();
    assert!(store.load().unwrap().chats.is_empty());
    store.save(&state).unwrap();
    store.back_up();
    store.load().unwrap();

    fs::write(&store.path, b"").unwrap();
    let Err(error) = store.load() else {
        panic!("an emptied database read as a fresh start");
    };
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert!(error.to_string().contains("每日副本"));
    store.restore_latest().unwrap();
    assert_state(&Store::new(store.path.clone()).load().unwrap(), &state);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn a_database_gone_from_beside_its_copies_is_not_read_as_a_fresh_start() {
    // Read as one, its attachments were swept away on the next start and its copies
    // pushed out of `backups/` by those of the new history a few days later.
    let store = store();
    let state = fixture();
    store.save(&state).unwrap();
    store.back_up();
    store.load().unwrap();
    fs::remove_file(&store.path).unwrap();
    let Err(error) = store.load() else {
        panic!("a missing database read as a fresh start");
    };
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert!(error.to_string().contains("每日副本"));
    store.restore_latest().unwrap();
    assert_state(&Store::new(store.path.clone()).load().unwrap(), &state);

    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();

    // Starting afresh instead keeps the copies aside.
    let store = self::store();
    store.save(&state).unwrap();
    store.back_up();
    store.load().unwrap();
    fs::remove_file(&store.path).unwrap();
    assert!(store.load().is_err());
    let aside = store.set_aside().unwrap();
    assert!(aside.join("backups").read_dir().unwrap().next().is_some());
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn no_copy_is_made_where_it_would_leave_too_little_room_to_save() {
    const MIB: u64 = 1 << 20;
    assert!(room_for_backup(10 * MIB, Some(200 * MIB)));
    assert!(!room_for_backup(10 * MIB, Some(140 * MIB)));
    assert!(!room_for_backup(500 * MIB, Some(1000 * MIB)));
    assert!(room_for_backup(500 * MIB, None));
    assert!(!room_for_backup(u64::MAX, Some(u64::MAX - 1)));
}

#[test]
fn an_empty_or_misdated_copy_is_never_the_one_offered() {
    let store = store();
    let state = fixture();
    store.save(&state).unwrap();
    // Made while the clock was set years ahead: by when it was written, it is the oldest.
    fs::create_dir_all(backups(&store)).unwrap();
    let ahead = backups(&store).join("state-2099-01-01.sqlite3");
    fs::copy(&store.path, &ahead).unwrap();
    fs::File::options()
        .write(true)
        .open(&ahead)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))
        .unwrap();
    store.back_up();
    store.load().unwrap();
    let today = backups(&store).join(format!("state-{}.sqlite3", crate::domain::date::today()));
    assert_eq!(store.latest_backup().unwrap(), today);

    // One a power cut left empty under its name is passed over, and refused.
    let empty = backups(&store).join("state-2000-01-01.sqlite3");
    fs::write(&empty, b"").unwrap();
    assert_eq!(store.latest_backup().unwrap(), today);
    fs::write(&store.path, b"damaged ".repeat(200)).unwrap();
    assert!(store.restore(&empty).is_err());
    assert_eq!(fs::read(&store.path).unwrap(), b"damaged ".repeat(200));

    // The next day's copy leaves out the empty one.
    fs::remove_file(&store.path).unwrap();
    let store = Store::new(store.path.clone());
    store.save(&state).unwrap();
    fs::remove_file(&today).unwrap();
    store.back_up();
    store.load().unwrap();
    assert!(!empty.exists() && today.exists() && ahead.exists());
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn a_window_left_open_makes_the_next_day_s_copy_once_it_saves() {
    let store = store();
    let state = fixture();
    store.save(&state).unwrap();
    store.back_up();
    store.load().unwrap();
    let copy = backups(&store).join(format!("state-{}.sqlite3", crate::domain::date::today()));
    assert!(copy.exists());
    fs::remove_file(&copy).unwrap();
    // The same day: none again.
    store.back_up_on_a_new_day();
    store.load().unwrap();
    assert!(!copy.exists());
    // The next day, as the clock reads it after midnight.
    *store.copied_on.borrow_mut() = "2000-01-01".into();
    store.back_up_on_a_new_day();
    store.load().unwrap();
    assert!(copy.exists());
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}
