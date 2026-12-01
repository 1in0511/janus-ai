//! Runtime probe of the macOS HTML preview policy.
//!
//! Builds a WKWebView exactly as `src/platform/macos/preview.rs` (`WebContent::new` and
//! `InlinePreview::sync`) does: a default `WKWebViewConfiguration` with a
//! non-persistent data store, then `loadHTMLString:baseURL:nil` with the previewed
//! HTML unchanged. The page then tries to reach a local server (image, fetch,
//! navigation) and to read a local file. Every request the server sees is printed,
//! and the probe exits with status 1 if there was any.
//!
//! The app's preview code lives in the binary crate and needs eframe's window, so it is
//! reproduced here rather than called; keep the two in step.
//!
//! Run on macOS: `cargo run --example preview_probe`. The page is wrapped the way
//! `src/platform/preview_policy.rs::sandbox_html` wraps it; with `JANUS_PROBE_RAW=1` it
//! is loaded unwrapped, as the macOS preview did before that policy applied there.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("preview_probe: macOS only; not run on this platform");
}

#[cfg(target_os = "macos")]
fn main() {
    macos::run();
}

#[cfg(target_os = "macos")]
mod macos {
    use objc2::{
        class, msg_send, msg_send_id,
        rc::{Allocated, Retained},
        runtime::AnyObject,
    };
    use objc2_app_kit::NSView;
    use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, NSString, NSURL};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
        time::Duration,
    };

    #[link(name = "WebKit", kind = "framework")]
    unsafe extern "C" {}

    pub fn run() {
        let _main = MainThreadMarker::new().expect("the probe must run on the main thread");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buffer = [0u8; 4096];
                let n = stream.read(&mut buffer).unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..n]);
                let line = request.lines().next().unwrap_or_default().to_owned();
                seen.lock().unwrap().push(line);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                );
            }
        });
        let base = format!("http://127.0.0.1:{port}");
        let html = format!(
            r#"<!doctype html><html><body>
<img src="{base}/image">
<link rel="stylesheet" href="{base}/stylesheet">
<script>
fetch("{base}/script-fetch").catch(() => {{}});
fetch("file:///etc/hosts").then(r => r.text())
  .then(t => fetch("{base}/file-read?bytes=" + t.length))
  .catch(e => fetch("{base}/file-read-blocked"));
setTimeout(() => {{ location.href = "{base}/navigated"; }}, 1500);
</script></body></html>"#
        );
        let html = if std::env::var_os("JANUS_PROBE_RAW").is_none() {
            format!(
                "<!doctype html><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data: blob:; media-src data: blob:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; frame-src 'none'; form-action 'none'; base-uri 'none'\"><title>probe</title>{html}"
            )
        } else {
            html
        };
        // SAFETY: the same public WebKit selectors as the app's preview, on the main thread.
        unsafe {
            let _app: Retained<AnyObject> = msg_send_id![class!(NSApplication), sharedApplication];
            let configuration: Retained<AnyObject> =
                msg_send_id![class!(WKWebViewConfiguration), new];
            let data_store: Retained<AnyObject> =
                msg_send_id![class!(WKWebsiteDataStore), nonPersistentDataStore];
            let _: () = msg_send![&*configuration, setWebsiteDataStore: &*data_store];
            let allocated: Allocated<NSView> = msg_send_id![class!(WKWebView), alloc];
            let frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(400., 300.));
            let web: Retained<NSView> =
                msg_send_id![allocated, initWithFrame: frame configuration: &*configuration];
            let _: Option<Retained<AnyObject>> = msg_send_id![&*web,
                loadHTMLString: &*NSString::from_str(&html) baseURL: Option::<&NSURL>::None];
            core_foundation::runloop::CFRunLoop::run_in_mode(
                core_foundation::runloop::kCFRunLoopDefaultMode,
                Duration::from_secs(5),
                false,
            );
            drop(web);
        }
        let hits = hits.lock().unwrap();
        println!(
            "PREVIEW-PROBE requests seen by the local server: {}",
            hits.len()
        );
        for hit in hits.iter() {
            println!("PREVIEW-PROBE {hit}");
        }
        // A previewed page must reach nothing: any request is a policy failure.
        if !hits.is_empty() {
            std::process::exit(1);
        }
    }
}
