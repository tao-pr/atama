//! The options of the `download` action, with servers on this computer.

use std::io::{BufRead, BufReader, Write};
use std::net::{IpAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use atama::actor::Actor;
use atama::download::{
    AddressRule, DownloadOptions, GuardedResolver, address, file_name, is_public, public_only, save,
};
use ureq::Agent;
use ureq::http::Uri;
use ureq::unversioned::transport::DefaultConnector;

fn temp_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("dl_{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A server that answers each request with `head` (the status line and the
/// headers) and `body`. After the body, it waits for `wait`.
fn serve(head: &str, body: &[u8], wait: Duration) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let response = [format!("HTTP/1.1 {head}\r\n\r\n").as_bytes(), body].concat();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let (mut stream, response) = (stream.unwrap(), response.clone());
            thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while line != "\r\n" {
                    line.clear();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                }
                let _ = stream.write_all(&response);
                thread::sleep(wait);
            });
        }
    });
    url
}

/// A server for a small file of the type `mime`.
fn serve_type(mime: &str) -> String {
    let head = format!("200 OK\r\nContent-Type: {mime}\r\nContent-Length: 4\r\nConnection: close");
    serve(&head, b"data", Duration::ZERO)
}

fn download(options: &str, dir: &Path, input: &str) -> Result<String, String> {
    let statement = format!("download output_dir={} {options}", dir.display());
    statement.parse::<Actor>().expect(&statement).act(input)
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn files_with_the_same_name_get_numbers() {
    let dir = temp_dir("same_name");
    let url = serve_type("application/pdf");
    let input = format!("{url}/a/document.pdf\n{url}/b/document.pdf\n{url}/c/document.pdf\n");
    let actor: Actor = format!("foreach download output_dir={}", dir.display())
        .parse()
        .unwrap();

    let output = actor.act(&input).unwrap();
    let paths: Vec<PathBuf> = output.lines().map(PathBuf::from).collect();
    assert_eq!(
        paths,
        ["document.pdf", "document-2.pdf", "document-3.pdf"].map(|name| dir.join(name))
    );
}

#[test]
fn downloads_at_the_same_time_get_different_files() {
    let dir = temp_dir("parallel");
    let url = serve_type("text/csv");
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let (dir, url) = (dir.clone(), format!("{url}/data.csv"));
            thread::spawn(move || download("", &dir, &url).unwrap())
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    assert_eq!(names(&dir).len(), 8);
}

#[test]
#[cfg(unix)]
fn a_link_with_the_name_of_the_file_is_not_followed() {
    let dir = temp_dir("link_name");
    let target = dir.join("target.txt");
    let files = dir.join("files");
    std::fs::create_dir(&files).unwrap();
    // The target does not exist, so a write through the link makes it.
    std::os::unix::fs::symlink(&target, files.join("a.csv")).unwrap();
    let url = format!("{}/a.csv", serve_type("text/csv"));

    let path = download("", &files, &url).unwrap();
    assert_eq!(PathBuf::from(path), files.join("a-2.csv"));
    let path = download("overwrite=true", &files, &url).unwrap();
    assert_eq!(PathBuf::from(path), files.join("a.csv"));
    assert!(!target.exists());
}

#[test]
fn a_failed_overwrite_keeps_the_old_file() {
    let dir = temp_dir("failed_overwrite");
    std::fs::write(dir.join("a.csv"), "old").unwrap();
    let url = serve("200 OK\r\nContent-Length: 100", b"short", Duration::ZERO);
    download("overwrite=true", &dir, &format!("{url}/a.csv")).unwrap_err();
    assert_eq!(names(&dir), ["a.csv"]);
    assert_eq!(std::fs::read_to_string(dir.join("a.csv")).unwrap(), "old");
}

#[test]
fn allow_mime_saves_only_its_types() {
    let dir = temp_dir("mime");
    let options = "allow_mime=application/pdf,text/csv";
    let url = serve_type("Application/PDF; charset=binary");
    let path = download(options, &dir, &format!("{url}/pdf/2401.12345")).unwrap();
    assert_eq!(PathBuf::from(path), dir.join("2401.12345.pdf"));

    let url = serve_type("text/html; charset=utf-8");
    let err = download(options, &dir, &format!("{url}/report.pdf")).unwrap_err();
    assert!(err.contains("has the type `text/html`"), "{err}");

    let url = serve("200 OK\r\nContent-Length: 4", b"data", Duration::ZERO);
    let err = download(options, &dir, &format!("{url}/report.pdf")).unwrap_err();
    assert!(err.contains("has no `Content-Type`"), "{err}");
    assert_eq!(names(&dir), ["2401.12345.pdf"]);
}

#[test]
fn max_mb_stops_a_large_file() {
    let dir = temp_dir("max_mb");
    let body = vec![b'z'; 1_000_001];
    // The first server says the size, the second one does not.
    for head in [
        "200 OK\r\nContent-Length: 1000001\r\nConnection: close",
        "200 OK\r\nConnection: close",
    ] {
        let url = serve(head, &body, Duration::ZERO);
        let err = download("max_mb=1", &dir, &format!("{url}/big.csv")).unwrap_err();
        assert!(err.contains("is larger than 1 MB"), "{err}");
        assert_eq!(names(&dir), [""; 0]);
    }
    let url = serve("200 OK\r\nConnection: close", &body[1..], Duration::ZERO);
    let path = download("max_mb=1", &dir, &format!("{url}/fits.csv")).unwrap();
    assert_eq!(std::fs::metadata(path).unwrap().len(), 1_000_000);
}

#[test]
fn timeout_stops_a_slow_file() {
    let dir = temp_dir("timeout");
    let url = serve(
        "200 OK\r\nContent-Length: 100",
        b"part",
        Duration::from_secs(20),
    );
    let err = download("timeout=1s", &dir, &format!("{url}/slow.csv")).unwrap_err();
    assert!(err.contains("did not finish in 1s"), "{err}");
    assert_eq!(names(&dir), [""; 0]);
}

#[test]
fn sandbox_refuses_a_directory_outside_the_working_directory() {
    let url = format!("{}/a.csv", serve_type("text/csv"));
    let out = std::env::temp_dir().join("atama_dl_outside");
    download("sandbox=workdir", &out, &url).unwrap_err();
    assert!(!out.exists());
    download("sandbox=workdir", Path::new("./.atama/files"), &url).unwrap_err();
    assert!(!Path::new("./.atama/files").exists());
}

#[test]
fn sandbox_of_the_file_actions_refuses_files_outside() {
    let run = |statement: &str| statement.parse::<Actor>().unwrap().act("text");
    let out = std::env::temp_dir().join("atama_write_outside.txt");
    assert!(run("read_file ./Cargo.toml sandbox=workdir").is_ok());
    run("read_file /etc/hosts sandbox=workdir").unwrap_err();
    run(&format!("write_file {} sandbox=workdir", out.display())).unwrap_err();
    assert!(!out.exists());
}

#[test]
fn public_only_refuses_local_addresses() {
    let dir = temp_dir("public_only");
    let http = format!("{}/a.csv", serve_type("text/csv"));
    let err = download("public_only=true", &dir, &http).unwrap_err();
    assert!(err.contains("https"), "{err}");
    for url in [
        "https://127.0.0.1/a.csv",
        "https://10.0.0.1/a.csv",
        "https://169.254.169.254/a.csv",
        "https://[::1]/a.csv",
        "https://[::ffff:127.0.0.1]/a.csv",
        "https://localhost/a.csv",
    ] {
        let err = download("public_only=true timeout=5s", &dir, url).unwrap_err();
        assert!(err.contains("which is not public"), "{url}: {err}");
    }
    let err = download(
        "public_only=true timeout=5s",
        &dir,
        "https://127.0.0.1:8443/a",
    )
    .unwrap_err();
    assert!(err.contains("port 443"), "{err}");
    assert_eq!(names(&dir), [""; 0]);
}

/// Refuses the path `/private`, as `public_only` refuses a local address.
fn no_private_path(uri: &Uri, _: IpAddr) -> Result<(), String> {
    match uri.path() {
        "/private" => Err("refused by the rule".to_string()),
        _ => Ok(()),
    }
}

#[test]
fn the_rule_applies_to_a_redirect() {
    let dir = temp_dir("redirect");
    let private = serve_type("text/csv");
    let head = format!(
        "302 Found\r\nLocation: {private}/private\r\nContent-Length: 0\r\nConnection: close"
    );
    let url = serve(&head, b"", Duration::ZERO);
    let run = |rule: AddressRule| {
        let agent = Agent::with_parts(
            Agent::config_builder().http_status_as_error(false).build(),
            DefaultConnector::default(),
            GuardedResolver::new(rule),
        );
        let options = DownloadOptions::default();
        save(&agent, &format!("{url}/a.csv"), None, None, &dir, &options)
    };
    let err = run(no_private_path).unwrap_err();
    assert!(err.contains("refused by the rule"), "{err}");
    assert_eq!(names(&dir), [""; 0]);
    run(|_, _| Ok(())).unwrap();
    assert_eq!(names(&dir), ["a.csv"]);
}

#[test]
fn knows_public_addresses() {
    for address in ["1.1.1.1", "93.184.215.14", "100.128.0.1", "2606:4700::1111"] {
        assert!(is_public(address.parse().unwrap()), "{address}");
    }
    for address in [
        "0.0.0.0",
        "10.1.2.3",
        "100.64.0.1",
        "127.0.0.1",
        "169.254.169.254",
        "172.16.0.1",
        "192.0.0.1",
        "192.168.1.1",
        "198.18.0.1",
        "224.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "::ffff:8.8.8.8",
        "64:ff9b::a00:1",
        "2001:db8::1",
        "2002:7f00:1::",
        "fc00::1",
        "fe80::1",
        "ff02::1",
    ] {
        assert!(!is_public(address.parse().unwrap()), "{address}");
    }
    let public = "1.1.1.1".parse().unwrap();
    let rule = |uri: &str| public_only(&uri.parse().unwrap(), public);
    assert!(rule("https://x.test/a").is_ok());
    assert!(rule("https://x.test:443/a").is_ok());
    assert!(rule("https://x.test:8443/a").is_err());
    assert!(rule("http://x.test/a").is_err());
}

#[test]
fn makes_file_names() {
    let pdf: Option<&[&str]> = Some(&["pdf"]);
    for (url, extensions, name) in [
        ("https://x.test/a/b.zip?x=/c.txt#d", None, "b.zip"),
        ("https://x.test", None, "download"),
        ("https://x.test", pdf, "download.pdf"),
        ("https://x.test/a.PDF", pdf, "a.PDF"),
        ("https://x.test/get.php?id=1", pdf, "get.php.pdf"),
        ("https://x.test/.pdf", pdf, ".pdf.pdf"),
        ("https://x.test/a..", None, "a.."),
    ] {
        assert_eq!(file_name(url, extensions), name, "{url}");
    }
    let long = format!("https://x.test/{}.pdf", "ä".repeat(300));
    let name = file_name(&long, pdf);
    assert!(name.len() <= 204 && name.ends_with("ä.pdf"), "{name}");
}

#[test]
fn reads_one_address_from_the_input() {
    assert_eq!(address(Some("https://a.test"), "b"), Ok("https://a.test"));
    assert_eq!(address(None, " https://b.test\n"), Ok("https://b.test"));
    assert!(address(None, " \n").unwrap_err().contains("needs a URL"));
    let err = address(None, "a\nb").unwrap_err();
    assert!(err.contains("`foreach download`"), "{err}");
}
