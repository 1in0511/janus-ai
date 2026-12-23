use super::*;

#[test]
fn custom_services_are_available_with_a_valid_endpoint() {
    let mut settings = Settings::default();
    assert!(!settings.service_available(&settings.connection));
    settings.base_url = "https://models.example/v1".into();
    assert!(settings.service_available(&settings.connection));
}

#[test]
fn services_keep_independent_credentials_models_and_protocol_references() {
    let mut settings = Settings {
        connection: ModelService {
            base_url: "https://one.example/v1".into(),
            model: "one".into(),
            api_key: "first".into(),
            protocol: ApiProtocol::Responses,
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(settings.base_url, "https://one.example/v1");
    assert_eq!(settings.preferences.font_size, 15.);
    assert!(settings.auto_context_window);
    let first = settings.id;
    settings.add_service();
    settings.base_url = "https://two.example/v1".into();
    settings.api_key = "second".into();
    settings.model = "two".into();
    let second = settings.id;
    assert!(settings.switch_service(first));
    assert_eq!(settings.api_key, "first");
    assert_eq!(settings.model, "one");
    assert_eq!(settings.protocol, ApiProtocol::Responses);
    let mut loaded: Settings =
        serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
    assert!(loaded.switch_service(second));
    assert_eq!(loaded.model, "two");
    assert_eq!(loaded.api_key, "second");
    assert!(loaded.remove_service());
    assert!(loaded.remove_service());
    assert!(loaded.protocol == ApiProtocol::Auto);
    assert!(loaded.api_key.is_empty());
    assert!(!loaded.remove_service());
}

#[test]
fn model_windows_are_selected_per_model_and_survive_settings_serialization() {
    use crate::domain::model::{ContextSource, ModelContext};
    let mut settings = Settings::default();
    settings.model_contexts.insert(
        "a".into(),
        ModelContext::new(128000, None, ContextSource::ModelsDev).unwrap(),
    );
    settings.model_contexts.insert(
        "b".into(),
        ModelContext::new(200000, None, ContextSource::Service).unwrap(),
    );
    let mut restored: Settings =
        serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
    for (model, window) in [("a", 128000), ("b", 200000), ("unknown", 32768)] {
        restored.model = model.into();
        assert_eq!(restored.context_window(), window);
    }
    restored.model = "a".into();
    restored.auto_context_window = false;
    restored.context_window_tokens = 64000;
    assert_eq!(restored.context_window(), 64000);
    restored.add_service();
    assert_eq!(restored.context_window(), 32768);
    assert!(restored.model_contexts.is_empty());
}

#[test]
fn preferences_are_bounded_and_proxy_scopes_keep_local_addresses_direct() {
    let mut settings = Settings::default();
    settings.preferences.font_size = 100.;
    settings.preferences.line_spacing = f32::NAN;
    settings.requests.idle_seconds = 1000;
    settings.requests.total_seconds = 1;
    settings.normalize();
    assert_eq!(settings.preferences.font_size, 22.);
    assert_eq!(settings.preferences.line_spacing, 1.65);
    assert_eq!(settings.requests.total_seconds, 1000);
    settings.network = NetworkSettings {
        mode: ProxyMode::Custom,
        scope: ProxyScope::Both,
        proxy_url: "http://127.0.0.1:7890".into(),
        ..Default::default()
    };
    settings.network.validate().unwrap();
    let environment = settings.network.tool_environment().unwrap();
    assert!(
        environment
            .iter()
            .any(|(key, value)| key == "HTTPS_PROXY" && value == "http://127.0.0.1:7890")
    );
    assert!(
        environment
            .iter()
            .any(|(key, value)| key == "NO_PROXY" && value.to_string_lossy().contains("127.0.0.1"))
    );
    settings.network.scope = ProxyScope::Tools;
    assert_eq!(settings.network.for_model(), ProxyMode::Auto);
    settings.network.proxy_url = "file:///etc".into();
    assert!(settings.network.tool_environment().is_err());
}

#[test]
fn openai_is_the_default_and_needs_an_address() {
    assert_eq!(ModelService::default().provider, Provider::OpenAi);
    // A new service is not configured until an address is given.
    assert!(!ModelService::default().configured());
}

#[test]
fn services_named_by_default_follow_the_interface_language() {
    let mut settings = Settings::default();
    settings.connection.name = "默认服务".into();
    settings.other_services.push(ModelService {
        name: "My gateway".into(),
        ..Default::default()
    });
    // So are services added later and named by their number, unless the number is
    // another service's.
    settings.add_service();
    let id = settings.id;
    settings.other_services.push(ModelService {
        id: id + 1,
        name: format!("服务 {id}"),
        ..Default::default()
    });
    crate::i18n::english_on_this_thread(true);
    settings.localize_default_names();
    crate::i18n::english_on_this_thread(false);
    assert_eq!(settings.other_services[0].name, "My gateway");
    assert_eq!(settings.other_services[1].name, "Default service");
    assert_eq!(settings.connection.name, format!("Service {id}"));
    assert_eq!(settings.other_services[2].name, format!("服务 {id}"));
    settings.localize_default_names();
    assert_eq!(settings.other_services[1].name, "默认服务");
    assert_eq!(settings.connection.name, format!("服务 {id}"));
}

#[test]
fn chat_instructions_follow_the_default_ones_or_stand_alone() {
    let mut settings = Settings::default();
    settings.add_chat_instructions("  ");
    assert_eq!(settings.instructions, "");
    settings.add_chat_instructions(" Play a pirate. ");
    assert_eq!(settings.instructions, "Play a pirate.");
    let mut settings = Settings {
        instructions: "Answer in English.\n".into(),
        ..Default::default()
    };
    settings.add_chat_instructions("Play a pirate.");
    assert_eq!(
        settings.instructions,
        "Answer in English.\n\nFor this chat:\nPlay a pirate."
    );
}

/// A self-signed CA made for these tests; only the certificate, no key.
const TEST_CA: &str = "-----BEGIN CERTIFICATE-----
MIIBZTCCAQygAwIBAgIUeFEZeHVM64ylSKULcW+oi+lagOQwCgYIKoZIzj0EAwIw
GDEWMBQGA1UEAwwNSmFudXMgVGVzdCBDQTAgFw0yNjEyMTIwNzAyMzZaGA8yMTI2
MTExODA3MDIzNlowGDEWMBQGA1UEAwwNSmFudXMgVGVzdCBDQTBZMBMGByqGSM49
AgEGCCqGSM49AwEHA0IABIUuzjmV/jfKEao/UQUYR6BSc4uS+OMZyzoWB9LlAGWM
v42p+NlhXDukMzRfLVkSXmg5oKLJF0geDKzcprVGSRujMjAwMB0GA1UdDgQWBBRl
xcCSo2BzN5zSPDhcJRrXCeRcljAPBgNVHRMBAf8EBTADAQH/MAoGCCqGSM49BAMC
A0cAMEQCIDYc/KBG4KuY3BFrjwVO+RHqJCSON+vhn7jsyK4RGNs+AiBfSaZfpwEa
zpSWqG0mkpduQHWLDyHV3Dbdj13JBmm5Gw==
-----END CERTIFICATE-----
";

#[test]
fn extra_root_certificates_are_read_as_pem_or_der_and_a_bad_file_is_named() {
    use base64::Engine;
    let dir = tempfile::tempdir().unwrap();
    let mut network = NetworkSettings::default();
    assert!(network.certificates().unwrap().is_empty());

    let pem = dir.path().join("company-ca.pem");
    std::fs::write(&pem, format!("Company root\n{TEST_CA}")).unwrap();
    network.ca_certificates = format!(" {} ", pem.display());
    assert_eq!(network.certificates().unwrap().len(), 1);
    assert!(
        network
            .trust(reqwest::Client::builder())
            .unwrap()
            .build()
            .is_ok()
    );

    let bundle = dir.path().join("bundle.crt");
    std::fs::write(&bundle, format!("{TEST_CA}{TEST_CA}")).unwrap();
    network.ca_certificates = bundle.display().to_string();
    assert_eq!(network.certificates().unwrap().len(), 2);

    let body: String = TEST_CA
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect();
    let der = dir.path().join("company-ca.cer");
    std::fs::write(
        &der,
        base64::engine::general_purpose::STANDARD
            .decode(body)
            .unwrap(),
    )
    .unwrap();
    network.ca_certificates = der.display().to_string();
    assert_eq!(network.certificates().unwrap().len(), 1);

    for (name, content) in [
        ("notes.txt", "not a certificate".as_bytes()),
        (
            "broken.pem",
            "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n".as_bytes(),
        ),
    ] {
        let file = dir.path().join(name);
        std::fs::write(&file, content).unwrap();
        network.ca_certificates = file.display().to_string();
        let error = network.certificates().unwrap_err();
        assert!(
            error.contains(name) && error.contains("没有可用的证书"),
            "{error}"
        );
        // Requests then fail to start rather than go without the certificate.
        assert!(
            network
                .trust(reqwest::Client::builder())
                .map_or(true, |builder| builder.build().is_err())
        );
    }
    network.ca_certificates = dir.path().join("missing.pem").display().to_string();
    assert!(network.certificates().unwrap_err().contains("missing.pem"));
    // A named pipe, which nothing writes to, is refused rather than waited on.
    #[cfg(unix)]
    {
        let pipe = dir.path().join("pipe.pem");
        let name = std::ffi::CString::new(pipe.display().to_string()).unwrap();
        // SAFETY: `name` is a valid C string that outlives the call.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        network.ca_certificates = pipe.display().to_string();
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(network.certificates());
        });
        let error = receive
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the pipe was waited on")
            .unwrap_err();
        assert!(error.contains("普通文件"), "{error}");
    }
}

#[test]
fn with_no_file_chosen_the_one_node_or_openssl_is_pointed_at_is_trusted() {
    let dir = tempfile::tempdir().unwrap();
    let one = dir.path().join("company-ca.pem");
    std::fs::write(&one, TEST_CA).unwrap();
    let two = dir.path().join("bundle.pem");
    std::fs::write(&two, format!("{TEST_CA}{TEST_CA}")).unwrap();
    let broken = dir.path().join("broken.pem");
    std::fs::write(&broken, "not a certificate").unwrap();
    let set = |variables: &[(&str, &std::path::Path)]| {
        VARIABLES.with_borrow_mut(|set| {
            set.clear();
            for (name, path) in variables {
                set.insert((*name).into(), format!(" {} ", path.display()));
            }
        });
    };
    let mut network = NetworkSettings::default();
    assert!(network.certificates_from_environment(true).is_none());
    assert!(network.trusted().unwrap().is_empty());

    set(&[("SSL_CERT_FILE", &two)]);
    assert_eq!(
        network.certificates_from_environment(true),
        Some(("SSL_CERT_FILE", two.display().to_string()))
    );
    assert_eq!(network.trusted().unwrap().len(), 2);
    // Node's names only what it adds, so it comes first.
    set(&[("SSL_CERT_FILE", &two), ("NODE_EXTRA_CA_CERTS", &one)]);
    assert_eq!(network.trusted().unwrap().len(), 1);
    // A variable naming no file is passed over.
    let missing = dir.path().join("missing.pem");
    set(&[("NODE_EXTRA_CA_CERTS", &missing), ("SSL_CERT_FILE", &two)]);
    assert_eq!(network.trusted().unwrap().len(), 2);
    // One that holds no certificate is left out without stopping requests.
    set(&[("NODE_EXTRA_CA_CERTS", &broken)]);
    assert!(network.trusted().unwrap().is_empty());
    assert!(
        network
            .trust(reqwest::Client::builder())
            .unwrap()
            .build()
            .is_ok()
    );
    // A file chosen in the settings goes before them all, and its faults are said.
    set(&[("NODE_EXTRA_CA_CERTS", &two)]);
    network.ca_certificates = one.display().to_string();
    assert!(network.certificates_from_environment(true).is_none());
    assert_eq!(network.trusted().unwrap().len(), 1);
    network.ca_certificates = broken.display().to_string();
    assert!(
        network
            .trust(reqwest::Client::builder())
            .map_or(true, |builder| builder.build().is_err())
    );
    set(&[]);
}

#[test]
fn choosing_another_provider_drops_what_belonged_to_the_old_one() {
    let mut service = ModelService {
        name: "DeepSeek".into(),
        provider: Provider::DeepSeek,
        base_url: "https://api.deepseek.com/v1".into(),
        api_key: "old-key".into(),
        headers: r#"{"X-Api-Key":"old-secret"}"#.into(),
        custom_models: "deepseek-private".into(),
        model: "deepseek-chat".into(),
        known_models: vec!["deepseek-chat".into()],
        protocol: ApiProtocol::ChatCompletions,
        ..Default::default()
    };
    service.provider = Provider::OpenAi;
    service.provider_changed(Provider::DeepSeek);
    assert_eq!(service.base_url, Provider::OpenAi.base_url());
    assert!(service.api_key.is_empty());
    assert!(service.headers.is_empty());
    assert!(service.custom_models.is_empty());
    assert!(service.model.is_empty() && service.known_models.is_empty());
    assert_eq!(service.protocol, ApiProtocol::Auto);
    assert_eq!(service.name, Provider::OpenAi.label());
    // A name the user chose stays.
    service.name = "Work".into();
    service.provider = Provider::Anthropic;
    service.provider_changed(Provider::OpenAi);
    assert_eq!(service.name, "Work");
}

#[test]
fn the_system_proxy_reaches_commands_with_its_exceptions() {
    let text = "<dictionary> {
  ExceptionsList : <array> {
    0 : *zhihu.com
    1 : *.local
    2 : localhost
    3 : 127.*
    4 : 192.168.*
    5 : 172.2*
    6 : 10.0.0.*
    7 : 169.254/16
  }
  HTTPEnable : 1
  HTTPPort : 7890
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 7891
  HTTPSProxy : 127.0.0.1
  SOCKSEnable : 1
  SOCKSPort : 7892
  SOCKSProxy : 127.0.0.1
  __SCOPED__ : <dictionary> {
    en0 : <dictionary> {
      HTTPEnable : 0
      HTTPProxy : 10.1.1.1
    }
  }
}";
    let (proxies, bypass) = super::network::system_proxy_from(text);
    let proxies: Vec<_> = proxies.iter().map(|(k, v)| format!("{k}={v}")).collect();
    assert_eq!(
        proxies,
        [
            "HTTP_PROXY=http://127.0.0.1:7890",
            "http_proxy=http://127.0.0.1:7890",
            "HTTPS_PROXY=http://127.0.0.1:7891",
            "https_proxy=http://127.0.0.1:7891",
        ]
    );
    assert_eq!(
        bypass,
        "zhihu.com,.local,localhost,127.0.0.0/8,192.168.0.0/16,10.0.0.0/24,169.254.0.0/16"
    );
    let off = text.replace("HTTPEnable : 1", "HTTPEnable : 0");
    let (proxies, _) = super::network::system_proxy_from(&off);
    assert_eq!(proxies.len(), 2, "{proxies:?}");
    assert!(super::network::system_proxy_from("").0.is_empty());
    let six = text.replace("HTTPSProxy : 127.0.0.1", "HTTPSProxy : ::1");
    let (proxies, _) = super::network::system_proxy_from(&six);
    assert_eq!(proxies[2].1, "http://[::1]:7891");
}

#[test]
fn pasted_api_keys_lose_a_bearer_prefix_quotes_and_line_breaks() {
    for (pasted, key) in [
        ("  sk-abc123  ", "sk-abc123"),
        ("Bearer sk-abc123", "sk-abc123"),
        ("bearer  sk-abc123\n", "sk-abc123"),
        ("\"sk-abc123\"", "sk-abc123"),
        ("'sk-abc123'", "sk-abc123"),
        ("sk-abc\n123", "sk-abc123"),
        ("Bearer", "Bearer"),
        ("", ""),
        ("密钥 ", "密钥"),
    ] {
        assert_eq!(clean_key(pasted), key, "{pasted:?}");
    }
    let mut settings = Settings::default();
    settings.connection.api_key = "Bearer \"sk-abc123\"".into();
    settings.normalize();
    assert_eq!(settings.api_key, "sk-abc123");
}

#[test]
fn a_first_start_finds_the_first_provider_whose_variable_holds_a_key() {
    assert_eq!(environment_provider(), None);
    VARIABLES.with_borrow_mut(|variables| {
        variables.insert("OPENROUTER_API_KEY".into(), "sk-or-environment".into());
        variables.insert("GOOGLE_API_KEY".into(), "  ".into());
    });
    assert_eq!(
        environment_provider(),
        Some((Provider::OpenRouter, "OPENROUTER_API_KEY"))
    );
    // Providers come in the order Settings lists them, and a provider's second
    // variable counts too.
    VARIABLES.with_borrow_mut(|variables| {
        variables.insert("GOOGLE_API_KEY".into(), "AIza-environment".into())
    });
    assert_eq!(
        environment_provider(),
        Some((Provider::Gemini, "GOOGLE_API_KEY"))
    );
    VARIABLES.with_borrow_mut(|variables| variables.clear());
}

#[test]
fn a_proxy_the_login_shell_exports_reaches_every_client_when_janus_has_none() {
    use super::network::{auto_variables_from, client_proxies};
    use std::ffi::OsString;
    let none = |_: &str| None;
    let login = |key: &str| match key {
        "https_proxy" => Some("127.0.0.1:7890".to_owned()),
        "no_proxy" => Some("corp.example".to_owned()),
        _ => None,
    };
    let system = || {
        (
            vec![("HTTP_PROXY".to_owned(), "http://10.0.0.1:8080".to_owned())],
            String::new(),
        )
    };
    let shown = |variables: Vec<(OsString, OsString)>| -> Vec<String> {
        variables
            .into_iter()
            .map(|(key, value)| format!("{}={}", key.to_string_lossy(), value.to_string_lossy()))
            .collect()
    };
    // Opened from the Finder: Janus has none, the login shell has one.
    let from_login = auto_variables_from(&none, &login, system);
    assert_eq!(
        shown(from_login),
        [
            "https_proxy=127.0.0.1:7890",
            "HTTPS_PROXY=127.0.0.1:7890",
            "NO_PROXY=corp.example,localhost,127.0.0.1,::1,[::1]",
            "no_proxy=corp.example,localhost,127.0.0.1,::1,[::1]",
        ]
    );
    // Janus's own goes first, the system's last.
    let own = |key: &str| (key == "HTTPS_PROXY").then(|| "http://proxy.own:3128".to_owned());
    assert!(shown(auto_variables_from(&own, &login, system))[0].contains("proxy.own"));
    assert_eq!(
        shown(auto_variables_from(&none, &none, system))[0],
        "HTTP_PROXY=http://10.0.0.1:8080"
    );
    assert!(auto_variables_from(&none, &none, || (Vec::new(), String::new())).is_empty());
    // A SOCKS proxy alone is left to the client, which cannot use it.
    let socks = [("all_proxy".into(), "socks5://127.0.0.1:7891".into())];
    assert!(client_proxies(&socks).is_none());

    // The address without a scheme is used as an HTTP proxy.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let proxied = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 1024];
        let read = stream.read(&mut request).unwrap();
        let _ = stream.write_all(
            b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        String::from_utf8_lossy(&request[..read]).into_owned()
    });
    let variables = [
        ("http_proxy".into(), format!("{address}").into()),
        ("NO_PROXY".into(), "localhost".into()),
    ];
    let client = client_proxies(&variables)
        .unwrap()
        .into_iter()
        .fold(reqwest::Client::builder().no_proxy(), |builder, proxy| {
            builder.proxy(proxy)
        })
        .build()
        .unwrap();
    let status = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(client.get("http://janus-proxy-test.invalid/models").send())
        .unwrap()
        .status();
    assert_eq!(status, 204);
    let request = proxied.join().unwrap();
    assert!(
        request.starts_with("GET http://janus-proxy-test.invalid/models HTTP/1.1"),
        "{request}"
    );
}

#[test]
fn a_socks_proxy_alone_is_named_as_why_a_direct_connection_may_have_failed() {
    use super::network::{auto_variables_from, socks_only};
    let none = |_: &str| None;
    let nothing = || (Vec::new(), String::new());
    let socks = |key: &str| (key == "all_proxy").then(|| " socks5://127.0.0.1:7890 ".to_owned());
    assert_eq!(
        socks_only(&auto_variables_from(&none, &socks, nothing)).as_deref(),
        Some("all_proxy=socks5://127.0.0.1:7890")
    );
    // Beside an HTTP proxy it is no reason: that one is used.
    let both = |key: &str| match key {
        "all_proxy" => Some("socks5h://127.0.0.1:7890".to_owned()),
        "https_proxy" => Some("http://127.0.0.1:7890".to_owned()),
        _ => None,
    };
    assert!(socks_only(&auto_variables_from(&none, &both, nothing)).is_none());
    assert!(socks_only(&auto_variables_from(&none, &none, nothing)).is_none());
    // Its user name and password are never shown.
    for value in [
        "socks5://alice:s3cret@proxy.example:1080",
        "socks5h://alice:s3cret@[::1]:1080/",
        "socks5://alice:s3cret@proxy example:1080",
    ] {
        let named = |key: &str| (key == "all_proxy").then(|| value.to_owned());
        let shown = socks_only(&auto_variables_from(&none, &named, nothing)).unwrap();
        assert!(
            !shown.contains("alice") && !shown.contains("s3cret"),
            "{shown}"
        );
        assert!(shown.starts_with("all_proxy=socks5"), "{shown}");
    }
}

#[test]
fn a_server_on_a_port_many_programs_use_is_taken_for_it_only_where_its_list_names_it() {
    use LocalServer::*;
    // Ollama and LM Studio answer at their own paths and ports.
    assert!(Ollama.serves(None) && LmStudio.serves(None));
    for (server, owner) in [(LlamaCpp, "llamacpp"), (Vllm, "vllm"), (SgLang, "sglang")] {
        assert!(server.serves(Some(owner)), "{owner}");
        // A web app's API, or another server's list, on the same port.
        assert!(!server.serves(None), "{owner}");
        assert!(!server.serves(Some("openai")), "{owner}");
    }
    assert!(!Vllm.serves(Some("sglang")));
}

#[test]
fn windows_proxy_settings_become_proxy_variables() {
    use super::network::internet_settings_proxy as read;
    let (proxies, bypass) = read(
        true,
        "127.0.0.1:7890",
        "localhost;127.*;10.*;*.corp;<local>",
    );
    assert_eq!(
        proxies,
        [
            ("HTTP_PROXY", "http://127.0.0.1:7890"),
            ("http_proxy", "http://127.0.0.1:7890"),
            ("HTTPS_PROXY", "http://127.0.0.1:7890"),
            ("https_proxy", "http://127.0.0.1:7890"),
        ]
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
    );
    assert_eq!(bypass, "localhost,127.0.0.0/8,10.0.0.0/8,.corp");
    let (proxies, _) = read(true, "http=proxy:80;https=secure:443;socks=s:1080", "");
    assert_eq!(
        proxies,
        [
            ("HTTP_PROXY", "http://proxy:80"),
            ("http_proxy", "http://proxy:80"),
            ("HTTPS_PROXY", "http://secure:443"),
            ("https_proxy", "http://secure:443"),
        ]
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
    );
    assert!(read(false, "127.0.0.1:7890", "").0.is_empty());
    assert!(read(true, "socks=s:1080", "").0.is_empty());
}

#[test]
fn gnome_proxy_settings_become_proxy_variables() {
    use super::network::gnome_proxy_from as read;
    let listed = "org.gnome.system.proxy autoconfig-url ''
org.gnome.system.proxy ignore-hosts ['localhost', '127.0.0.0/8', '::1', '*.corp']
org.gnome.system.proxy mode 'manual'
org.gnome.system.proxy use-same-proxy true
org.gnome.system.proxy.http authentication-password ''
org.gnome.system.proxy.http host '127.0.0.1'
org.gnome.system.proxy.http port 7890
org.gnome.system.proxy.https host ''
org.gnome.system.proxy.https port 0
org.gnome.system.proxy.socks host '127.0.0.1'
org.gnome.system.proxy.socks port 7891
";
    let (proxies, bypass) = read(listed);
    assert_eq!(
        proxies,
        [
            ("HTTP_PROXY", "http://127.0.0.1:7890"),
            ("http_proxy", "http://127.0.0.1:7890"),
            ("HTTPS_PROXY", "http://127.0.0.1:7890"),
            ("https_proxy", "http://127.0.0.1:7890"),
        ]
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
    );
    assert_eq!(bypass, "localhost,127.0.0.0/8,::1,.corp");
    assert!(read(&listed.replace("'manual'", "'none'")).0.is_empty());
    assert!(read(&listed.replace("'manual'", "'auto'")).0.is_empty());
    assert!(read("").0.is_empty());
}

#[test]
fn the_cache_has_the_prices_its_service_is_known_for_where_no_list_says_them() {
    use crate::domain::model::{ContextSource, ModelContext, Price, PriceStep};
    let listed = Price {
        input: 4.,
        output: 20.,
        steps: vec![PriceStep {
            over: 200_000,
            price: Price {
                input: 8.,
                ..Default::default()
            },
        }],
        ..Default::default()
    };
    let settings = |provider, base_url: &str, model: &str, price: &Price| {
        let mut settings = Settings::default();
        settings.connection.provider = provider;
        settings.connection.base_url = base_url.into();
        let mut context = ModelContext::new(200_000, None, ContextSource::Service).unwrap();
        context.price = Some(price.clone());
        settings.model_contexts.insert(model.into(), context);
        settings.model_price(model).unwrap()
    };
    let anthropic = Provider::Anthropic.base_url();
    let price = settings(Provider::Anthropic, anthropic, "claude-opus-5-6", &listed);
    assert_eq!((price.write_rate(), price.read_rate()), (1.25, 1.));
    assert_eq!(price.steps[0].price.cache_write, Some(10.));
    let gateway = "https://gateway.example/anthropic";
    let price = settings(Provider::OpenAi, gateway, "claude-opus-5-6", &listed);
    assert_eq!(price.write_rate(), 1.25);
    // Another protocol, or another vendor's model on this one, and a price that is known.
    let gateway = "https://gateway.example/v1";
    let price = settings(Provider::OpenAi, gateway, "claude-opus-5-6", &listed);
    assert_eq!(price.write_rate(), 1.);
    let price = settings(Provider::Anthropic, anthropic, "other-1", &listed);
    assert_eq!(price.write_rate(), 1.);
    let openai = Provider::OpenAi.base_url();
    let price = settings(Provider::OpenAi, openai, "gpt-5.6-sol", &listed);
    assert_eq!((price.write_rate(), price.read_rate()), (1.25, 1.));
    let price = settings(Provider::OpenAi, gateway, "openai/gpt-5.6-sol", &listed);
    assert_eq!(price.write_rate(), 1.25);
    let price = settings(Provider::OpenAi, openai, "gpt-5.5", &listed);
    assert_eq!(price.write_rate(), 1.);
    // Alibaba lists what a write costs for some models, and no reading price.
    let alibaba = Provider::Qwen.base_url();
    let price = settings(Provider::Qwen, alibaba, "qwen3.6-plus", &listed);
    assert_eq!((price.read_rate(), price.write_rate()), (0.1, 1.25));
    let price = settings(Provider::Qwen, alibaba, "glm-5.3", &listed);
    assert_eq!((price.read_rate(), price.write_rate()), (1., 1.));
    let known = Price {
        cache_write: Some(8.),
        ..listed
    };
    let price = settings(Provider::Anthropic, anthropic, "claude-opus-5-6", &known);
    assert_eq!(price.write_rate(), 2.);
}
