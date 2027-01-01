use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    time::Instant,
};

const BEFORE: &str = r#"{"name":"Mic","pad":0,"trim":3,"trimRange":"-5:20","phase":-1}"#;
const AFTER: &str = r#"{"name":"Mic","pad":0,"trim":-4,"trimRange":"-5:20"}"#;

fn simulate(replies: &'static [&'static str]) -> (Input, JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let input = Input {
        address: listener.local_addr().unwrap(),
        bank: 1,
        channel: 2,
    };
    listener.set_nonblocking(true).unwrap();
    let worker = thread::spawn(move || {
        let mut requests = vec![];
        for reply in replies {
            let start = Instant::now();
            let mut sock = loop {
                match listener.accept() {
                    Ok((s, _)) => break s,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && start.elapsed() < Duration::from_secs(4) =>
                    {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            sock.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut reader = BufReader::new(&sock);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let mut len = 0;
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = n.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; len];
            reader.read_exact(&mut body).unwrap();
            request.push_str(&String::from_utf8(body).unwrap());
            requests.push(request);
            write!(
                sock,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                reply.len(),
                reply
            )
            .unwrap();
        }
        requests
    });
    (input, worker)
}

#[test]
fn only_supported_explicit_changes_are_sent_and_read_back() {
    let (input, server) = simulate(&[
        BEFORE, BEFORE, BEFORE, BEFORE, BEFORE, "{}", AFTER, BEFORE, "{}", BEFORE,
    ]);
    let guard = Permit::acquire(input.address).unwrap();
    assert_eq!(
        input.request(None).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    drop(guard);
    let run = |change| input.request(change).unwrap().join().unwrap();
    let current = run(None).unwrap();
    assert_eq!(current.phase, Some(true));
    assert_eq!(current.phantom, None);
    assert!(run(Some(Change::Phantom(true))).is_err());
    assert!(run(Some(Change::Trim(21))).is_err());
    assert_eq!(run(Some(Change::Pad(false))).unwrap(), current);
    assert_eq!(run(Some(Change::Trim(-4))).unwrap().trim, Some(-4));
    assert!(
        run(Some(Change::Pad(true)))
            .unwrap_err()
            .contains("readback")
    );
    let requests = server.join().unwrap();
    for (i, r) in requests.iter().enumerate() {
        match i {
            5 => assert_eq!(
                r,
                "POST /datastore/ext/ibank/1/ch/2/trim HTTP/1.1\r\njson=%7B%22value%22%3A-4%7D"
            ),
            8 => assert_eq!(
                r,
                "POST /datastore/ext/ibank/1/ch/2/pad HTTP/1.1\r\njson=%7B%22value%22%3A1%7D"
            ),
            _ => assert_eq!(r, "GET /datastore/ext/ibank/1/ch/2 HTTP/1.1\r\n"),
        }
    }
}

#[test]
fn malformed_and_unresponsive_inputs_fail_closed() {
    let (input, server) = simulate(&[
        "not json",
        r#"{"name":"x","trimRange":"9:1"}"#,
        r#"{"pad":1}"#,
    ]);
    for _ in 0..3 {
        assert!(
            input
                .request(Some(Change::Pad(false)))
                .unwrap()
                .join()
                .unwrap()
                .is_err()
        );
    }
    assert!(server.join().unwrap().iter().all(|s| s.starts_with("GET ")));
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let input = Input {
        address: silent.local_addr().unwrap(),
        ..input
    };
    let err = input
        .exchange(None, Duration::from_millis(100))
        .unwrap_err();
    assert!(err.to_lowercase().contains("timeout"), "{err}");
}
