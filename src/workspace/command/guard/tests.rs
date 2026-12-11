use super::*;
use crate::{
    agent::run_request,
    workspace::{TerminalManager, Workspace, fixture},
};
use serde_json::{Value, json};
use std::{
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::Arc,
};

#[test]
#[ignore = "internal process-guard subprocess fixture"]
fn guard_entry() {
    let directory = std::env::var_os("JANUS_GUARD_FIXTURE_DIRECTORY").unwrap();
    watch(io::stdin().lock(), Path::new(&directory)).unwrap();
}

#[test]
#[ignore = "internal command-owner subprocess fixture"]
fn owner_entry() {
    let root = std::env::var_os("JANUS_OWNER_FIXTURE_DIRECTORY").unwrap();
    let workspace = Workspace::open(Path::new(&root)).unwrap();
    let command = r#"/usr/bin/python3 -u -c 'import http.server,json,os; server=http.server.HTTPServer(("127.0.0.1",0),http.server.SimpleHTTPRequestHandler); json.dump({"port":server.server_port,"home":os.environ["HOME"]},open("server-state","w")); server.serve_forever()'"#;
    let args = json!({"command":command});
    if std::env::var_os("JANUS_OWNER_FIXTURE_PERSISTENT").as_deref()
        == Some(std::ffi::OsStr::new("1"))
    {
        let manager = TerminalManager::new(workspace);
        run_request(manager.execute("start_process", &args, Arc::new(|| {}))).unwrap();
        std::thread::park();
        drop(manager);
    } else {
        run_request(async {
            Ok(workspace
                .execute_async("run_command", &args.to_string(), |_| {})
                .await)
        })
        .unwrap();
    }
    panic!("owner fixture should be terminated by its parent test");
}

struct Owner(Child);
impl Drop for Owner {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn terminating_or_killing_the_app_owner_stops_servers_and_cleans_private_directories() {
    let unrelated = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    for persistent in [false, true] {
        for signal in [libc::SIGTERM, libc::SIGKILL] {
            let root = fixture();
            let mut owner = Owner(
                Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "workspace::command::guard::tests::owner_entry",
                        "--ignored",
                    ])
                    .env_clear()
                    .env("JANUS_OWNER_FIXTURE_DIRECTORY", &root)
                    .env(
                        "JANUS_OWNER_FIXTURE_PERSISTENT",
                        if persistent { "1" } else { "0" },
                    )
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .process_group(0)
                    .spawn()
                    .unwrap(),
            );
            // A sandboxed server in a debug build can take a while on a busy runner.
            let deadline = Instant::now() + Duration::from_secs(20);
            let state: Value = loop {
                if let Ok(text) = fs::read_to_string(root.join("server-state")) {
                    if let Ok(state) = serde_json::from_str(&text) {
                        break state;
                    }
                }
                assert!(
                    owner.0.try_wait().unwrap().is_none(),
                    "owner exited before the server started"
                );
                assert!(Instant::now() < deadline, "fixture server did not start");
                std::thread::sleep(Duration::from_millis(10));
            };
            let port = state["port"].as_u64().unwrap() as u16;
            let home = PathBuf::from(state["home"].as_str().unwrap());
            #[cfg(target_os = "macos")]
            assert!(home.is_dir());
            #[cfg(target_os = "linux")]
            assert_eq!(home, PathBuf::from("/janus-tmp/home"));
            assert!(TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).is_ok());
            // SAFETY: this is the exact live subprocess owned by this test.
            assert_eq!(unsafe { libc::kill(owner.0.id() as i32, signal) }, 0);
            owner.0.wait().unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                let listening = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).is_ok();
                if !listening && !home.exists() {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "owned server or private home survived app exit: persistent={persistent}, signal={signal}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(TcpStream::connect(unrelated.local_addr().unwrap()).is_ok());
            drop(owner);
            fs::remove_dir_all(root).unwrap();
        }
    }
}
