use super::*;

async fn loopback(valid_pin: bool) -> (Box<dyn TerminalHandle>, tokio::task::JoinHandle<()>) {
    let (client, task) = loopback::create(valid_pin, false).await.unwrap();
    let handle = client
        .open(&OpenTerminalRequest {
            session_id: "loopback".into(),
            size: TerminalSize { cols: 80, rows: 24 },
            shell_path: String::new(),
            cwd: None,
        })
        .unwrap();
    (handle, task)
}

#[tokio::test]
async fn pinned_session_resizes_and_echoes_and_rejects_mismatch() {
    for valid in [true, false] {
        let (mut handle, server) = loopback(valid).await;
        tokio::task::spawn_blocking(move || {
            let events = handle.take_events().unwrap();
            let read = || events.recv_timeout(Duration::from_secs(10)).unwrap();
            if valid {
                assert_eq!(read(), TerminalEvent::Output(b"ready".to_vec()));
                handle
                    .resize(TerminalSize {
                        cols: 100,
                        rows: 30,
                    })
                    .unwrap();
                assert_eq!(read(), TerminalEvent::Output(b"100x30".to_vec()));
                handle.write("你好".as_bytes()).unwrap();
                assert_eq!(read(), TerminalEvent::Output("你好".as_bytes().to_vec()));
                handle.close(CloseReason::LocalRequest).unwrap();
                assert!(matches!(read(), TerminalEvent::Exit(_)));
            } else {
                assert!(
                    matches!(read(),TerminalEvent::Exit(error) if error.contains("fingerprint"))
                );
            }
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), server)
            .await
            .unwrap()
            .unwrap();
    }
}
