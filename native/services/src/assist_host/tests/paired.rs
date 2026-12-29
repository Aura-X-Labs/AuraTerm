//! Real native host and guest against an isolated loopback admission and
//! relay. The relay only forwards frames, so the endpoints must agree on
//! their own admission, permission, grid and disconnection state.
use super::*;
use crate::assist_client::{self, AssistClientState};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
};
use tokio_tungstenite::{tungstenite::Message, WebSocketStream};

const TAB: &str = "guest-tab";
type Socket = WebSocketStream<TcpStream>;

async fn receive(socket: &mut Socket) -> Value {
    let frame = socket.next().await.unwrap().unwrap().into_text().unwrap();
    serde_json::from_str(&frame).unwrap()
}

async fn to_host(socket: &mut Socket, host: &Harness, id: &str) {
    let mut frame = receive(socket).await;
    frame["session_id"] = json!(ASSIST_ID);
    frame["connection_id"] = json!(id);
    host.feed(frame).await;
}

async fn to_guest(socket: &mut Socket, host: &mut Harness, count: usize) {
    for _ in 0..count {
        let frame = host.next_frame().await;
        socket
            .send(Message::Text(frame["frame"].to_string()))
            .await
            .unwrap();
    }
}

async fn connect(host: &mut Harness, guest: &ServiceContext, id: &str) -> Socket {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay = format!("ws://{}", listener.local_addr().unwrap());
    let http = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", http.server_addr().to_ip().unwrap());
    let admission = tokio::task::spawn_blocking(move || {
        let mut request = http.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(request.url(), "/assist/v1/join");
        let body: Value = serde_json::from_reader(request.as_reader()).unwrap();
        assert_eq!(
            body,
            json!({"route_code":"BCDF","client":"auraterm","protocol_version":1})
        );
        let grant = json!({"assist_id":ASSIST_ID,"ticket":"test-ticket","relay_url":relay});
        request
            .respond(tiny_http::Response::from_string(grant.to_string()))
            .unwrap();
    });
    let state = guest.state::<AssistClientState>();
    let code = format!("BCDF-{}", host.secret);
    let (joined, socket) = tokio::join!(
        assist_client::join_session(
            guest,
            state.inner(),
            &origin,
            TAB.into(),
            code,
            Some("Guest".into())
        ),
        async {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let auth = receive(&mut socket).await;
            assert_eq!(auth["ticket"], "test-ticket");
            host.feed(json!({"kind":"ASSIST_INIT","session_id":ASSIST_ID,"connection_id":id,"protocol_version":1})).await;
            let ok = json!({"kind":"AUTH_OK","connection_id":id,"role":"assist_guest"});
            socket.send(Message::Text(ok.to_string())).await.unwrap();
            to_host(&mut socket, host, id).await;
            to_guest(&mut socket, host, 1).await;
            to_host(&mut socket, host, id).await;
            to_guest(&mut socket, host, 1).await;
            to_host(&mut socket, host, id).await;
            socket
        }
    );
    admission.await.unwrap();
    let joined = joined.unwrap();
    let status = assist_status(State { value: &host.state })
        .unwrap()
        .unwrap();
    assert_eq!(status.guests.len(), 1);
    let pending = &status.guests[0];
    assert_eq!(pending.role, "pending");
    assert_eq!(pending.client, "auraterm");
    assert_eq!(pending.display_name, "Guest");
    assert_eq!(pending.fingerprint, joined.fingerprint);
    socket
}

async fn wait_event(
    events: &mut mpsc::UnboundedReceiver<(String, Value)>,
    name: &str,
    predicate: impl Fn(&Value) -> bool,
) {
    while let Some((event, payload)) = events.recv().await {
        if event == name && predicate(&payload) {
            return;
        }
    }
    panic!("missing {name}");
}

async fn exercise() {
    let mut host = harness(ControlPolicy::OnRequest, true);
    let root = tempfile::tempdir().unwrap();
    let (tx, mut events) = mpsc::unbounded_channel();
    let guest = ServiceContext::new(
        root.path().to_owned(),
        Arc::new(FakePort {
            hub: Arc::new(TerminalEventHub::new()),
            written: Arc::default(),
        }),
        move |name, event| {
            let _ = tx.send((name.to_owned(), event));
        },
    );
    assert_ne!(guest.config_dir(), host.app.context.config_dir());
    let state_event = "assist-client-state:guest-tab";
    for id in ["first", "rejoined"] {
        let mut socket = connect(&mut host, &guest, id).await;
        wait_event(&mut events, state_event, |v| {
            v["state"] == "pending_approval"
        })
        .await;
        let client = guest.state::<AssistClientState>();
        assert_eq!(client.tabs.role(TAB).as_deref(), Some("viewer"));
        let app = host.app.context.clone();
        let state = State { value: &host.state };
        assist_respond_join(app.clone(), state, id.into(), JoinDecision::AllowView)
            .await
            .unwrap();
        to_guest(&mut socket, &mut host, 2).await;
        wait_event(&mut events, state_event, |v| {
            v["state"] == "active" && v["role"] == "viewer"
        })
        .await;
        wait_event(&mut events, "pty-output:guest-tab", |v| {
            v["data"] == "\x1b[2J\x1b[H"
        })
        .await;
        if id == "first" {
            crate::cloud_bridge::cloud_bridge_report_size(
                State { value: &host.state },
                LOCAL_ID.into(),
                144,
                48,
            )
            .await
            .unwrap();
            to_guest(&mut socket, &mut host, 1).await;
            wait_event(&mut events, state_event, |v| {
                v["cols"] == 144 && v["rows"] == 48
            })
            .await;
            assist_client::assist_request_control(guest.state(), TAB.into())
                .await
                .unwrap();
            to_host(&mut socket, &host, id).await;
            let status = assist_status(State { value: &host.state })
                .unwrap()
                .unwrap();
            assert!(status.guests[0].control_requested);
            assist_set_role(
                app.clone(),
                State { value: &host.state },
                id.into(),
                "controller".into(),
                Some(60),
            )
            .await
            .unwrap();
            to_guest(&mut socket, &mut host, 2).await;
            wait_event(&mut events, state_event, |v| v["role"] == "controller").await;
            assist_client::write_assist_input(guest.state(), TAB.into(), "ok\r".into())
                .await
                .unwrap();
            to_host(&mut socket, &host, id).await;
            to_guest(&mut socket, &mut host, 1).await;
            assert_eq!(*host.written.lock().unwrap(), [b"ok\r".to_vec()]);
            assist_revoke_all_control(app, State { value: &host.state })
                .await
                .unwrap();
            to_guest(&mut socket, &mut host, 2).await;
            wait_event(&mut events, state_event, |v| v["role"] == "viewer").await;
            assist_client::write_assist_input(guest.state(), TAB.into(), "blocked".into())
                .await
                .unwrap();
            assert!(
                tokio::time::timeout(Duration::from_millis(150), socket.next())
                    .await
                    .is_err()
            );
        }
        drop(socket);
        host.feed(json!({"kind":"E2EE_CLOSE","session_id":ASSIST_ID,"connection_id":id}))
            .await;
        wait_event(&mut events, "pty-exit:guest-tab", |_| true).await;
        assert!(!client.tabs.contains(TAB));
        assert!(assist_status(State { value: &host.state })
            .unwrap()
            .unwrap()
            .guests
            .is_empty());
    }
    assert_eq!(*host.written.lock().unwrap(), [b"ok\r".to_vec()]);
}

#[test]
fn isolated_native_host_and_guest_approve_resize_revoke_disconnect_and_rejoin() {
    crate::runtime().block_on(async {
        tokio::time::timeout(Duration::from_secs(30), exercise())
            .await
            .expect("local assist round trip");
    });
}
