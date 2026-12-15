use super::*;
use crate::storage::attachments::Repository;

#[test]
fn loading_removes_attachment_files_no_chat_refers_to() {
    let store = store();
    let repository = Repository::new(&store.path);
    let sent = repository.add_bytes("sent.txt", b"sent").unwrap();
    let draft = repository.add_bytes("draft.txt", b"draft").unwrap();
    let deleted = repository.add_bytes("deleted.txt", b"deleted").unwrap();
    let removed_draft = repository.add_bytes("removed.txt", b"removed").unwrap();
    let path_of =
        |a: &crate::domain::attachment::Attachment| a.path.as_ref().unwrap().to_path_buf();

    let mut state = fixture();
    state.chats[0].messages[0].attachments.push(sent.clone());
    state.chats[0].draft_attachments = vec![draft.clone(), removed_draft.clone()];
    let mut doomed = Chat::new(99);
    doomed.draft_attachments.push(deleted.clone());
    state.chats.push(doomed);
    store.save(&state).unwrap();

    // The user deletes a chat and drops one draft attachment; only rows change.
    state.chats.retain(|chat| chat.id != 99);
    state.chats[0].draft_attachments.pop();
    state.chats[0].touch();
    store.save(&state).unwrap();
    assert!(path_of(&deleted).exists() && path_of(&removed_draft).exists());

    // A file that is not an attachment is never touched.
    let directory = path_of(&sent).parent().unwrap().to_path_buf();
    fs::write(directory.join("notes.txt"), "keep").unwrap();

    let loaded = Store::new(store.path.clone()).load().unwrap();
    assert!(path_of(&sent).exists() && path_of(&draft).exists());
    assert!(!path_of(&deleted).exists(), "deleted chat's file is swept");
    assert!(
        !path_of(&removed_draft).exists(),
        "removed draft's file is swept"
    );
    assert!(directory.join("notes.txt").exists());
    // What is still referenced loads and reads back.
    let mut kept = loaded.chats[0].messages[0].attachments[0].clone();
    crate::storage::attachments::hydrate(&mut kept).unwrap();
    assert_eq!(kept.data.as_deref(), Some(&b"sent"[..]));
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn a_history_gone_with_no_copies_but_its_attachments_left_is_not_a_fresh_start() {
    // A history too big to copy each day, or on a disk too full for copies, has none:
    // read as a fresh start once its file is gone or emptied, the next start would
    // sweep every attachment away.
    for emptied in [false, true] {
        let store = store();
        let repository = Repository::new(&store.path);
        let sent = repository.add_bytes("sent.txt", b"sent").unwrap();
        let mut state = fixture();
        state.chats[0].messages[0].attachments.push(sent.clone());
        store.save(&state).unwrap();
        assert!(store.latest_backup().is_none());
        if emptied {
            fs::write(&store.path, b"").unwrap();
        } else {
            fs::remove_file(&store.path).unwrap();
        }
        let Err(error) = store.load() else {
            panic!("a lost history read as a fresh start (emptied: {emptied})");
        };
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert!(error.to_string().contains("附件"), "{error}");
        // Started afresh on purpose, the files are kept aside.
        let aside = store.set_aside().unwrap();
        let name = sent.path.as_ref().unwrap().file_name().unwrap();
        assert!(aside.join("attachments").join(name).exists());
        fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
    }
    // Other files there, or none at all, are a fresh start as before.
    let store = store();
    let directory = store.path.with_file_name("attachments");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("notes.txt"), "keep").unwrap();
    assert!(store.load().unwrap().chats.is_empty());
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn a_database_that_fails_to_load_sweeps_nothing() {
    let store = store();
    let repository = Repository::new(&store.path);
    let kept = repository.add_bytes("kept.txt", b"kept").unwrap();
    let mut state = fixture();
    state.chats[0].draft_attachments.push(kept.clone());
    store.save(&state).unwrap();
    let db = Connection::open(&store.path).unwrap();
    db.execute_batch("PRAGMA user_version=99;").unwrap();
    drop(db);
    assert!(Store::new(store.path.clone()).load().is_err());
    assert!(kept.path.as_ref().unwrap().exists());
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn an_unreadable_database_is_set_aside_with_its_attachments_and_saving_starts_over() {
    let store = store();
    let repository = Repository::new(&store.path);
    let kept = repository.add_bytes("kept.txt", b"kept").unwrap();
    let mut state = fixture();
    state.chats[0].draft_attachments.push(kept.clone());
    store.save(&state).unwrap();
    let db = Connection::open(&store.path).unwrap();
    db.execute_batch("PRAGMA user_version=99;").unwrap();
    drop(db);
    assert!(store.load().is_err());
    // A journal left by an interrupted write travels with its database.
    let journal = store.path.with_file_name("state.sqlite3-journal");
    fs::write(&journal, b"stale journal").unwrap();
    // So do the daily copies, which the copies of the new database would push out.
    let copies = store.path.with_file_name("backups");
    fs::create_dir(&copies).unwrap();
    fs::write(copies.join("state-2026-12-01.sqlite3"), b"good day").unwrap();

    let backup = store.set_aside().unwrap();
    fs::remove_file(copies.join("state-2026-12-01.sqlite3")).unwrap();
    assert_eq!(
        fs::read(backup.join("backups/state-2026-12-01.sqlite3")).unwrap(),
        b"good day"
    );
    assert!(!store.path.exists() && !journal.exists());
    assert!(backup.join("state.sqlite3").exists());
    assert_eq!(
        fs::read(backup.join("state.sqlite3-journal")).unwrap(),
        b"stale journal"
    );
    let file = kept.path.as_ref().unwrap();
    let name = file.file_name().unwrap();
    assert_eq!(
        fs::read(backup.join("attachments").join(name)).unwrap(),
        b"kept"
    );

    // Saving starts over in a new database, whose startup sweep may then remove the
    // original attachment file; the copy set aside with the old database remains.
    let fresh = fixture();
    store.save(&fresh).unwrap();
    assert_eq!(store.load().unwrap().chats.len(), fresh.chats.len());
    assert!(!file.exists());
    assert_eq!(
        fs::read(backup.join("attachments").join(name)).unwrap(),
        b"kept"
    );
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn a_picture_too_large_for_a_service_is_kept_smaller_and_others_as_they_are() {
    let store = store();
    let repository = Repository::new(&store.path);
    let png = |width: u32, height: u32| {
        let picture = image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x ^ y) % 239) as u8])
        });
        let mut bytes = std::io::Cursor::new(Vec::new());
        picture
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    };
    // A panorama wider than Claude takes.
    let wide = png(9000, 40);
    let mut kept = repository.add_bytes("wide.png", &wide).unwrap();
    assert_eq!(kept.media_type, "image/jpeg");
    crate::storage::attachments::hydrate(&mut kept).unwrap();
    let (width, height) =
        image::ImageReader::new(std::io::Cursor::new(kept.data.unwrap().to_vec()))
            .with_guessed_format()
            .unwrap()
            .into_dimensions()
            .unwrap();
    assert!(width <= 1568 && height >= 1, "{width}x{height}");
    // An ordinary screenshot stays exactly as it was.
    let small = png(800, 600);
    let mut kept = repository.add_bytes("small.png", &small).unwrap();
    assert_eq!(kept.media_type, "image/png");
    crate::storage::attachments::hydrate(&mut kept).unwrap();
    assert_eq!(kept.data.as_deref(), Some(small.as_slice()));
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn tests_keep_away_from_the_everyday_history() {
    // An app in a test has no store of its own, and puts pasted files and read pages
    // beside this path: in the data folder, they piled up among the user's attachments.
    let everyday = janus::paths::default_data_directory();
    assert!(!Store::default_path().starts_with(&everyday));
    assert!(Store::default_path().starts_with(std::env::temp_dir()));
    // And so do the snapshots and command caches kept for it.
    let cache = Store::new(Store::default_path()).cache("sandbox", std::path::Path::new("/w"));
    assert!(
        cache.starts_with(std::env::temp_dir()),
        "{}",
        cache.display()
    );
}
