//! Pin the externally visible message for a gate-refused deletion.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::time::Duration;

#[test]
fn delete_refusal_preserves_cli_stderr() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind stub");
    let endpoint = format!("http://{}", listener.local_addr().expect("stub address"));
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept CLI request");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("set timeout");
        let mut reader = BufReader::new(&mut stream);
        let mut line = String::new();
        reader.read_line(&mut line).expect("request line");
        assert_eq!(line, "DELETE /speechtotext/v1/jobs/job_6 HTTP/1.1\r\n");
        loop {
            line.clear();
            let count = reader.read_line(&mut line).expect("request headers");
            assert_ne!(count, 0, "request ended before headers");
            if line == "\r\n" {
                break;
            }
        }
        let body =
            r#"{"reason":"retention period has not elapsed","rule_text":"MiFID II Art 16(7)"}"#;
        write!(
            stream,
            "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
        .expect("write refusal");
    });

    let output = Command::new(env!("CARGO_BIN_EXE_voicegate"))
        .env_remove("RUST_BACKTRACE")
        .env_remove("RUST_LIB_BACKTRACE")
        .args([
            "--endpoint",
            &endpoint,
            "--api-key",
            "test-key",
            "jobs",
            "delete",
            "job_6",
            "--force",
        ])
        .output()
        .expect("run CLI");

    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).expect("UTF-8 stderr"),
        "Error: API error: HTTP 403 Forbidden: {\"reason\":\"retention period has not elapsed\",\"rule_text\":\"MiFID II Art 16(7)\"}\n"
    );
    server.join().expect("stub completed");
}
