use super::*;
use crate::{
    domain::{Chat, SavedState},
    storage::{Store, archive},
};

/// A store of its own: tests run at once can read the same time, to the microsecond on
/// macOS, so a counter tells them apart.
fn store() -> Store {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    Store::new(
        std::env::temp_dir()
            .join(format!(
                "janus-attachments-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ))
            .join("state.sqlite3"),
    )
}

#[test]
fn files_are_owned_and_survive_restart_retry_and_portable_export() {
    let store = store();
    let repository = Repository::new(&store.path);
    fs::create_dir_all(store.path.parent().unwrap()).unwrap();
    let original = store.path.with_file_name("original.rs");
    fs::write(&original, "fn main() { println!(\"你好\"); }\n").unwrap();
    let attachment = repository.add_file(&original).unwrap();
    fs::remove_file(&original).unwrap();
    let mut chat = Chat::new(1);
    chat.draft_attachments.push(attachment);
    let messages = chat.begin(String::new());
    assert_eq!(chat.title, "original.rs");
    assert_eq!(messages.last().unwrap().attachments.len(), 1);
    chat.append_answer("done");
    chat.draft_attachments
        .push(repository.add_bytes("draft.txt", b"unsent draft").unwrap());
    chat.restart_from(0, "").unwrap();
    let request = chat.context();
    assert_eq!(request.last().unwrap().attachments[0].name, "original.rs");
    assert_eq!(chat.draft_attachments[0].name, "draft.txt");
    let mut state = SavedState {
        chats: vec![chat],
        ..Default::default()
    };
    store.save(&state).unwrap();
    let loaded = store.load().unwrap();
    assert_eq!(loaded.chats[0].messages[0].attachments.len(), 1);
    assert!(loaded.chats[0].messages[0].attachments[0].data.is_none());
    let database = fs::read(&store.path).unwrap();
    assert!(
        !database
            .windows(b"println!".len())
            .any(|bytes| bytes == b"println!")
    );
    let export = store.path.with_file_name("backup.json");
    // An attachment whose file is gone is left out, and the rest is still backed up.
    let mut chats = loaded.chats;
    let mut gone = repository.add_bytes("gone.txt", b"gone soon").unwrap();
    fs::remove_file(gone.path.as_deref().unwrap()).unwrap();
    gone.data = None;
    chats[0].messages[0].attachments.push(gone);
    assert_eq!(archive::export(&export, chats).unwrap(), 1);
    // A backup is portable: remove originals, then import into another data root.
    fs::remove_dir_all(store.path.with_file_name("attachments")).unwrap();
    let other = store.path.with_file_name("other").join("state.sqlite3");
    let imported = archive::import_into(&export, &other).unwrap().chats;
    let mut attachment = imported[0].messages[0].attachments[0].clone();
    hydrate(&mut attachment).unwrap();
    assert!(attachment.text().unwrap().contains("你好"));
    let gone = &imported[0].messages[0].attachments[1];
    assert_eq!(gone.name, "gone.txt");
    assert!(gone.path.is_none() && gone.data.is_none());
    state.chats[0].draft_attachments.clear();
    state.chats[0].touch();
    store.save(&state).unwrap();
    assert!(store.load().unwrap().chats[0].draft_attachments.is_empty());
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn inputs_are_bounded_validated_and_never_trust_serialized_paths() {
    let store = store();
    let repository = Repository::new(&store.path);
    assert!(repository.add_bytes("binary.bin", &[0, 1, 2]).is_err());
    assert!(repository.add_bytes("bad.pdf", b"not a PDF").is_err());
    // A stray line before the header is fine in a file named as a PDF, and only there.
    let late = b"\r\n%PDF-1.4\n%%EOF\n";
    assert_eq!(
        repository.add_bytes("late.pdf", late).unwrap().media_type,
        "application/pdf"
    );
    assert!(
        repository
            .add_bytes("notes.txt", b"about %PDF-1.4 headers")
            .is_ok_and(|file| file.media_type != "application/pdf")
    );
    assert!(
        repository
            .add_bytes("large.txt", &vec![b'x'; MAX_FILE_BYTES + 1])
            .is_err()
    );
    // A long log is taken, to be sent in part where it does not fit.
    assert!(
        repository
            .add_bytes("long.log", "line\n".repeat(400_000).as_bytes())
            .is_ok()
    );
    // A BMP or TIFF picture is kept as one every service takes.
    let scan =
        crate::workspace::tools::image::tests::encoded(40, 30, false, image::ImageFormat::Tiff);
    assert_eq!(
        repository.add_bytes("scan.tiff", &scan).unwrap().media_type,
        "image/jpeg"
    );
    assert!(
        repository
            .add_bytes("photo.gif", b"GIF89a\x01\0\x01\0")
            .is_err()
    );
    let mut file = repository.add_bytes("source.txt", b"hello").unwrap();
    let mut metadata = serde_json::to_value(&file).unwrap();
    metadata["path"] = serde_json::json!("/etc/passwd");
    let mut restored: Attachment = serde_json::from_value(metadata).unwrap();
    assert!(restored.path.is_none());
    restored.id = "../../etc/passwd".into();
    assert!(repository.bind(&mut restored).is_err());
    assert!(check_count(&vec![file.clone(); MAX_ATTACHMENTS], &[file.clone()]).is_err());
    fs::write(file.path.as_ref().unwrap().as_ref(), b"changed").unwrap();
    assert!(hydrate(&mut file).is_err());
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn office_files_are_kept_as_their_text() {
    let store = store();
    let repository = Repository::new(&store.path);
    let document = crate::office::tests::zip(
        &[(
            "word/document.xml",
            "<w:document><w:body><w:p><w:r><w:t>会议纪要</w:t><w:br/><w:t>Page\u{c}two</w:t></w:r></w:p></w:body></w:document>",
        )],
        &[],
    );
    let mut file = repository.add_bytes("纪要.docx", &document).unwrap();
    assert_eq!(file.media_type, "text/plain");
    hydrate(&mut file).unwrap();
    assert_eq!(file.text(), Some("会议纪要\nPagetwo"));
    // A notebook is kept without the base64 of its pictures.
    let plot = "iVBORw0KGgo".repeat(200_000);
    let mut notebook = repository
        .add_bytes(
            "分析.ipynb",
            crate::office::tests::notebook_with_plot(&plot).as_bytes(),
        )
        .unwrap();
    hydrate(&mut notebook).unwrap();
    let kept = notebook.text().unwrap();
    assert!(
        kept.contains("[2.1 MB of base64 left out]") && kept.len() < 1000,
        "{kept}"
    );
    // So is one larger than a text file may be, as its pictures made it.
    let folder = store.path.parent().unwrap();
    fs::create_dir_all(folder).unwrap();
    let large = folder.join("plots.ipynb");
    let plot = "iVBORw0KGgo".repeat(1_200_000);
    fs::write(&large, crate::office::tests::notebook_with_plot(&plot)).unwrap();
    let mut notebook = repository.add_file(&large).unwrap();
    hydrate(&mut notebook).unwrap();
    let kept = notebook.text().unwrap();
    assert!(kept.contains("画图") && kept.len() < 1000, "{kept}");
    let damaged = repository.add_bytes("broken.xlsx", b"PK\x03\x04 cut short");
    assert!(damaged.unwrap_err().starts_with("broken.xlsx："));
    // Word, Excel and PowerPoint 97–2003 files are read; a damaged one says so.
    let damaged = repository.add_bytes("old.ppt", b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1");
    assert!(damaged.unwrap_err().starts_with("old.ppt："));
    let damaged = repository.add_bytes("old.doc", b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1");
    assert!(damaged.unwrap_err().contains("损坏"));
    let mut old = repository
        .add_bytes(
            "old.doc",
            include_bytes!("../../office/fixtures/textedit-english.doc"),
        )
        .unwrap();
    hydrate(&mut old).unwrap();
    assert!(old.text().unwrap().starts_with("Plain English line."));
    // Restoring a backup adds the text kept before, under the file's own name.
    let mut restored = repository
        .add_bytes("纪要.docx", "会议纪要".as_bytes())
        .unwrap();
    hydrate(&mut restored).unwrap();
    assert_eq!(restored.text(), Some("会议纪要"));
    // Text that starts the way some picture formats do is still text.
    for start in ["P2P networks", "BMW sales"] {
        let file = repository
            .add_bytes("notes.docx", start.as_bytes())
            .unwrap();
        assert_eq!(file.media_type, "text/plain");
    }
    let document = crate::office::tests::zip(
        &[(
            "word/document.xml",
            "<w:document><w:body><w:p><w:r><w:t>P2P networks</w:t></w:r></w:p></w:body></w:document>",
        )],
        &[],
    );
    assert!(repository.add_bytes("p2p.docx", &document).is_ok());
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn text_in_gbk_or_utf16_is_kept_as_utf8() {
    let store = store();
    let repository = Repository::new(&store.path);
    let mut file = repository
        .add_bytes(
            "销量.csv",
            b"\xc3\xfb\xb3\xc6,\xca\xfd\xc1\xbf\r\n\xc6\xbb\xb9\xfb,3",
        )
        .unwrap();
    hydrate(&mut file).unwrap();
    assert_eq!(file.text(), Some("名称,数量\r\n苹果,3"));
    let mut utf16 = vec![0xff, 0xfe];
    utf16.extend("备注".encode_utf16().flat_map(u16::to_le_bytes));
    let mut file = repository.add_bytes("notes.txt", &utf16).unwrap();
    hydrate(&mut file).unwrap();
    assert_eq!(file.text(), Some("备注"));
    let mut file = repository.add_bytes("names.csv", b"M\xfcller,3").unwrap();
    hydrate(&mut file).unwrap();
    assert_eq!(file.text(), Some("Müller,3"));
    // A picture too large is refused as one, not tried as text.
    let error = repository
        .add_bytes("huge.png", &vec![0xff; 11 << 20])
        .unwrap_err();
    assert!(error.contains("10 MB"), "{error}");
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn a_log_with_colour_codes_or_a_stray_control_character_is_kept_as_its_text() {
    let store = store();
    let repository = Repository::new(&store.path);
    let mut file = repository
        .add_bytes(
            "build.log",
            b"\x1b[32mPASS\x1b[0m tests\n\x1b]0;title\x07done\n",
        )
        .unwrap();
    hydrate(&mut file).unwrap();
    assert_eq!(file.media_type, "text/plain");
    assert_eq!(file.text(), Some("PASS tests\ndone\n"));
    // The end-of-file mark old editors on Windows wrote.
    let mut file = repository.add_bytes("notes.txt", b"hello\r\n\x1a").unwrap();
    hydrate(&mut file).unwrap();
    assert_eq!(file.text(), Some("hello\r\n"));
    // A binary file is still one.
    assert!(
        repository
            .add_bytes("data.bin", b"\x01\x02\x03abc")
            .is_err()
    );
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn an_office_file_over_ten_megabytes_is_read_whole_from_disk() {
    let store = store();
    let repository = Repository::new(&store.path);
    let folder = store.path.parent().unwrap();
    fs::create_dir_all(folder).unwrap();
    let filler = "0".repeat(MAX_FILE_BYTES + (1 << 20));
    let docx = crate::office::tests::zip(
        &[
            (
                "word/document.xml",
                "<w:document><w:body><w:p><w:r><w:t>季度报告</w:t></w:r></w:p></w:body></w:document>",
            ),
            ("word/media/scan.bin", &filler),
        ],
        &["word/media/scan.bin"],
    );
    assert!(docx.len() > MAX_FILE_BYTES);
    let path = folder.join("报告.docx");
    fs::write(&path, &docx).unwrap();
    let added = repository.add_file(&path).unwrap();
    assert_eq!(
        fs::read_to_string(added.path.as_deref().unwrap()).unwrap(),
        "季度报告"
    );
    // Past the larger limit it says so, rather than that the file is damaged.
    let error = repository
        .add_bytes("大.docx", &vec![b'P'; MAX_DOCUMENT_BYTES + 1])
        .unwrap_err();
    assert!(error.contains("50 MB"), "{error}");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_picture_over_ten_megabytes_is_kept_smaller_instead_of_refused() {
    let store = store();
    let repository = Repository::new(&store.path);
    // Noise, as photo content in a screenshot, makes a PNG far larger than 10 MB.
    let mut seed = 7u32;
    let noise = image::RgbImage::from_fn(2400, 2000, |_, _| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let [a, b, c, _] = seed.to_le_bytes();
        image::Rgb([a, b, c])
    });
    let path = store.path.with_file_name("Screenshot.png");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    image::DynamicImage::ImageRgb8(noise).save(&path).unwrap();
    assert!(fs::metadata(&path).unwrap().len() > MAX_FILE_BYTES as u64);
    let kept = repository.add_file(&path).unwrap();
    assert_eq!(kept.media_type, "image/jpeg");
    assert!(kept.byte_len <= 3 << 20);
    let stored = fs::read(kept.path.as_ref().unwrap().as_ref()).unwrap();
    let (width, height) = image::load_from_memory(&stored)
        .unwrap()
        .into_rgb8()
        .dimensions();
    assert_eq!(width.max(height), 1568);
    fs::remove_dir_all(store.path.parent().unwrap()).unwrap();
}

#[test]
fn a_folder_or_a_named_pipe_is_refused_without_waiting_on_it() {
    let store = store();
    let folder = store.path.parent().unwrap().to_path_buf();
    fs::create_dir_all(&folder).unwrap();
    let repository = Repository::new(&store.path);
    let error = repository.add_file(&folder).unwrap_err();
    assert!(error.contains("文件夹"), "{error}");
    let missing = repository.add_file(&folder.join("gone.txt")).unwrap_err();
    assert!(missing.contains("gone.txt"), "{missing}");

    // Opening a pipe would wait for something to write to it.
    #[cfg(unix)]
    {
        let pipe = folder.join("pipe");
        let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let (send, answer) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(Repository::new(&store.path).add_file(&pipe));
        });
        let error = answer
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("refused at once")
            .unwrap_err();
        assert!(
            error.contains("pipe") && error.contains("普通文件"),
            "{error}"
        );
    }
    fs::remove_dir_all(folder).unwrap();
}
