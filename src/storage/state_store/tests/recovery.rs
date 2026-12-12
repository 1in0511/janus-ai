//! History that must still open, import and save: pictures from an older Janus in a
//! backup, attachments naming no file, a database another program holds, and a data
//! file that went away while Janus ran.
use super::*;
use crate::storage::attachments::Repository;

#[test]
fn a_backup_holding_a_picture_an_older_janus_kept_whole_imports_it_smaller() {
    let store = store();
    let repository = Repository::new(&store.path);
    let picture = image::RgbImage::from_fn(9000, 40, |x, y| {
        image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x ^ y) % 239) as u8])
    });
    let mut wide = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut wide, image::ImageFormat::Png)
        .unwrap();
    let wide = wide.into_inner();
    // Kept as 1.0.2 kept it: the PNG as it was sent.
    let mut kept = repository.add_bytes("wide.txt", b"placeholder").unwrap();
    fs::write(kept.path.as_ref().unwrap().as_ref(), &wide).unwrap();
    kept.name = "wide.png".into();
    kept.media_type = "image/png".into();
    kept.byte_len = wide.len() as u64;
    let mut chat = Chat::new(1);
    chat.begin("看这张图".into());
    chat.messages[0].attachments.push(kept);
    let backup = store.path.with_file_name("backup.json");
    assert_eq!(
        crate::storage::archive::export(&backup, vec![chat]).unwrap(),
        0
    );

    let chats = crate::storage::archive::import_into(&backup, &store.path).unwrap();
    let restored = &chats[0].messages[0].attachments[0];
    assert_eq!(restored.media_type, "image/jpeg");
    let mut restored = restored.clone();
    crate::storage::attachments::hydrate(&mut restored).unwrap();
    assert_eq!(restored.byte_len as usize, restored.data.unwrap().len());
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn an_attachment_naming_no_file_of_ours_does_not_keep_the_history_from_opening() {
    let store = store();
    let repository = Repository::new(&store.path);
    let mut state = fixture();
    state.chats[0].messages[0]
        .attachments
        .push(repository.add_bytes("a.txt", b"a").unwrap());
    store.save(&state).unwrap();
    let db = Connection::open(&store.path).unwrap();
    db.execute(
        "UPDATE attachments SET metadata=?1",
        [r#"{"id":"x","name":"a.txt","media_type":"text/plain","byte_len":1}"#],
    )
    .unwrap();
    drop(db);

    let loaded = Store::new(store.path.clone()).load().unwrap();
    let attachment = &loaded.chats[0].messages[0].attachments[0];
    assert_eq!(attachment.name, "a.txt");
    assert!(attachment.path.is_none() && attachment.data.is_none());
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn a_database_another_program_holds_is_told_apart_from_a_damaged_one() {
    let store = store();
    store.save(&fixture()).unwrap();
    let holder = Connection::open(&store.path).unwrap();
    holder.execute_batch("BEGIN EXCLUSIVE;").unwrap();
    let error = Store::new(store.path.clone()).load().err().unwrap();
    assert_eq!(error.kind(), std::io::ErrorKind::ResourceBusy, "{error}");
    holder.execute_batch("ROLLBACK;").unwrap();
    drop(holder);

    fs::write(&store.path, b"not a database at all, only text").unwrap();
    let error = Store::new(store.path.clone()).load().err().unwrap();
    assert_eq!(error.kind(), std::io::ErrorKind::Other, "{error}");
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn a_data_file_gone_while_janus_runs_is_written_again_whole() {
    let store = store();
    let mut state = fixture();
    let mut second = Chat::new(8);
    second.begin("第二个对话".into());
    state.chats.push(second);
    store.save(&state).unwrap();

    fs::remove_file(&store.path).unwrap();
    state.chats[1].begin("又问了一句".into());
    // Only the changed chat would go into a new file: refused, and tried again whole.
    assert!(store.save(&state).is_err());
    store.save(&state).unwrap();
    let loaded = store.load().unwrap();
    assert_eq!(loaded.chats.len(), 2);
    assert_eq!(
        loaded.chats[0].messages.len(),
        state.chats[0].messages.len()
    );
    assert_eq!(
        loaded.chats[1].messages.len(),
        state.chats[1].messages.len()
    );
    assert_eq!(loaded.chats[1].messages[2].content, "又问了一句");
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}
