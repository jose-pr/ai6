use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::oneshot;

use super::*;
use crate::bounds::{Seconds, TimeLimit};
use crate::station::identity::{InvitationOptions, open_identity, open_peers, random};

/// A Station of a test: its identity, its peers and the listener it serves.
struct Station {
    dir: tempfile::TempDir,
    identity: Identity,
    store: TrustStore,
    service: Arc<PeerService>,
    address: String,
    _stop: oneshot::Sender<()>,
}

fn quiet(dir: &Path) -> (Identity, TrustStore) {
    let policy = Policy::default();
    (
        open_identity(dir).unwrap(),
        open_peers(dir, &policy).unwrap(),
    )
}

async fn station(limits: PeerLimits) -> Station {
    let dir = tempfile::tempdir().unwrap();
    let policy = Policy::default();
    let listen: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let service = PeerService::open(dir.path(), Some(listen), &policy, &limits)
        .unwrap()
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let (stop, stopped) = oneshot::channel::<()>();
    tokio::spawn(service.clone().serve_on(listener, async move {
        let _ = stopped.await;
    }));
    let (identity, store) = quiet(dir.path());
    Station {
        dir,
        identity,
        store,
        service,
        address,
        _stop: stop,
    }
}

fn an_hour() -> InvitationOptions {
    let mut options = InvitationOptions::default();
    options.valid_for = Duration::from_secs(3600);
    options
}

fn link_of(inviter: &Station, secret: Option<[u8; 32]>) -> JoinLink {
    JoinLink {
        inviter: inviter.identity.fingerprint(),
        secret,
        address: Some(inviter.address.clone()),
    }
}

async fn join_by(joiner: &Station, link: &JoinLink) -> Result<Joined, PairFailure> {
    join(
        &joiner.identity,
        &joiner.store,
        &Policy::default(),
        link,
        link.address.as_deref().unwrap(),
        "test Station",
        |_| {},
    )
    .await
}

async fn speak(from: &Station, to: &Station) -> Result<String, PairFailure> {
    greet(
        &from.identity,
        &to.identity.fingerprint(),
        &Policy::default(),
        &to.address,
    )
    .await
}

#[tokio::test]
async fn two_stations_pair_by_invitation_then_speak_ai6_station_1_pinned_both_ways() {
    let inviter = station(PeerLimits::default()).await;
    let joiner = station(PeerLimits::default()).await;
    // Strangers: neither has accepted the other, so the strict protocol refuses at the handshake.
    assert!(speak(&joiner, &inviter).await.is_err());
    assert!(speak(&inviter, &joiner).await.is_err());

    let invitation = inviter
        .store
        .invite(&random(), an_hour(), "the test")
        .unwrap();
    let joined = join_by(&joiner, &link_of(&inviter, Some(invitation.secret)))
        .await
        .unwrap();
    assert_eq!(joined.peer, inviter.identity.fingerprint());
    assert_eq!(joined.mode, "invitation");
    assert!(inviter.store.is_accepted(&joiner.identity.fingerprint()));
    assert!(joiner.store.is_accepted(&inviter.identity.fingerprint()));

    assert_eq!(speak(&joiner, &inviter).await.unwrap(), "ai6-station/1");
    assert_eq!(speak(&inviter, &joiner).await.unwrap(), "ai6-station/1");
}

#[tokio::test]
async fn a_station_nobody_accepted_gets_no_ai6_station_1_and_is_left_waiting() {
    let inviter = station(PeerLimits::default()).await;
    let stranger = station(PeerLimits::default()).await;
    // The stranger is not even pinned the other way round: it has not accepted the inviter.
    assert!(speak(&stranger, &inviter).await.is_err());
    // A joiner that pinned the inviter but was never accepted by it is refused too.
    stranger
        .store
        .accept_key(&coqui_peer_tls::certificate_key(inviter.identity.certificate_der()).unwrap())
        .unwrap();
    assert!(speak(&stranger, &inviter).await.is_err());
    let waiting = inviter.store.waiting().unwrap();
    assert!(
        waiting
            .iter()
            .any(|entry| entry.id == stranger.identity.fingerprint()),
        "it waits for an operator to accept it by hand"
    );
}

#[tokio::test]
async fn a_wrong_invitation_secret_is_refused_and_pins_nothing() {
    let inviter = station(PeerLimits::default()).await;
    let joiner = station(PeerLimits::default()).await;
    inviter
        .store
        .invite(&random(), an_hour(), "the test")
        .unwrap();
    let refused = join_by(&joiner, &link_of(&inviter, Some([7; 32])))
        .await
        .unwrap_err();
    assert!(
        refused.to_string().contains("not the one it holds"),
        "{refused}"
    );
    assert!(!inviter.store.is_accepted(&joiner.identity.fingerprint()));
    assert!(!joiner.store.is_accepted(&inviter.identity.fingerprint()));
}

#[tokio::test]
async fn an_expired_invitation_and_a_used_up_one_are_refused() {
    let inviter = station(PeerLimits::default()).await;
    let joiner = station(PeerLimits::default()).await;
    let mut short = InvitationOptions::default();
    short.valid_for = Duration::from_secs(1);
    let expiring = inviter.store.invite(&random(), short, "short").unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let refused = join_by(&joiner, &link_of(&inviter, Some(expiring.secret)))
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("expired"), "{refused}");
    assert!(!inviter.store.is_accepted(&joiner.identity.fingerprint()));

    // One use, then it is spent.
    let once = inviter.store.invite(&random(), an_hour(), "once").unwrap();
    join_by(&joiner, &link_of(&inviter, Some(once.secret)))
        .await
        .unwrap();
    let third = station(PeerLimits::default()).await;
    let spent = join_by(&third, &link_of(&inviter, Some(once.secret)))
        .await
        .unwrap_err();
    assert!(
        spent.to_string().contains("not the one it holds"),
        "{spent}"
    );
    assert!(!inviter.store.is_accepted(&third.identity.fingerprint()));
}

#[tokio::test]
async fn an_invitation_is_refused_when_the_station_that_answers_is_not_the_inviter() {
    let inviter = station(PeerLimits::default()).await;
    let impostor = station(PeerLimits::default()).await;
    let joiner = station(PeerLimits::default()).await;
    let invitation = inviter
        .store
        .invite(&random(), an_hour(), "the test")
        .unwrap();
    // The link names the inviter but the address is the impostor's: the secret is never sent.
    let mut link = link_of(&inviter, Some(invitation.secret));
    link.address = Some(impostor.address.clone());
    assert!(join_by(&joiner, &link).await.is_err());
    assert!(!impostor.store.is_accepted(&joiner.identity.fingerprint()));
    assert!(inviter.store.invitations().unwrap().len() == 1);
}

#[tokio::test]
async fn a_station_with_invitations_turned_off_refuses_them() {
    let inviter = station(PeerLimits {
        invitation: false,
        ..PeerLimits::default()
    })
    .await;
    let joiner = station(PeerLimits::default()).await;
    let invitation = inviter
        .store
        .invite(&random(), an_hour(), "the test")
        .unwrap();
    let refused = join_by(&joiner, &link_of(&inviter, Some(invitation.secret)))
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("turned off"), "{refused}");
}

/// A device-flow joiner and what the operator at the inviter does about its code.
async fn device_flow(
    operator: impl FnOnce(&Station, &str) + Send + 'static,
) -> (Station, Station, Result<Joined, PairFailure>) {
    let inviter = Arc::new(station(PeerLimits::default()).await);
    let joiner = station(PeerLimits::default()).await;
    let link = link_of(&inviter, None);
    let (code, shown) = std::sync::mpsc::channel::<String>();
    let desk_side = inviter.clone();
    let deciding = tokio::task::spawn_blocking(move || {
        let code = shown.recv_timeout(Duration::from_secs(20)).unwrap();
        operator(&desk_side, &code);
    });
    let result = join(
        &joiner.identity,
        &joiner.store,
        &Policy::default(),
        &link,
        &inviter.address,
        "the lab Station",
        move |shown| {
            code.send(shown.to_owned()).unwrap();
        },
    )
    .await;
    deciding.await.unwrap();
    let inviter = Arc::try_unwrap(inviter).ok().unwrap();
    (inviter, joiner, result)
}

#[tokio::test]
async fn the_device_flow_waits_for_the_operator_and_pins_on_approval() {
    let (inviter, joiner, result) = device_flow(|inviter, code| {
        let desk = inviter.service.desk();
        let device = desk.find_device("test", code).unwrap();
        // What the operator sees before deciding: who, from where, and the joiner's own word.
        assert_eq!(device.label, "the lab Station");
        assert!(device.source.is_some());
        desk.approve(&device).unwrap();
    })
    .await;
    let joined = result.unwrap();
    assert_eq!(joined.mode, "device flow");
    assert!(inviter.store.is_accepted(&joiner.identity.fingerprint()));
    assert!(joiner.store.is_accepted(&inviter.identity.fingerprint()));
    assert_eq!(speak(&joiner, &inviter).await.unwrap(), "ai6-station/1");
}

#[tokio::test]
async fn the_device_flow_refuses_and_pins_nothing_when_the_operator_denies() {
    let (inviter, joiner, result) = device_flow(|inviter, code| {
        let desk = inviter.service.desk();
        let device = desk.find_device("test", code).unwrap();
        desk.deny(&device).unwrap();
    })
    .await;
    let refused = result.unwrap_err();
    assert!(refused.to_string().contains("denied"), "{refused}");
    assert!(!inviter.store.is_accepted(&joiner.identity.fingerprint()));
    assert!(!joiner.store.is_accepted(&inviter.identity.fingerprint()));
}

#[tokio::test]
async fn a_station_with_the_device_flow_off_refuses_it() {
    let inviter = station(PeerLimits {
        device: false,
        ..PeerLimits::default()
    })
    .await;
    let joiner = station(PeerLimits::default()).await;
    let refused = join_by(&joiner, &link_of(&inviter, None))
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("turned off"), "{refused}");
}

#[tokio::test]
async fn pairing_by_pin_is_off_until_turned_on_and_a_wrong_pin_spends_the_tries() {
    // Off by default: nothing to show, and a joiner is told it is turned off.
    let strict = station(PeerLimits::default()).await;
    let joiner = station(PeerLimits::default()).await;
    let refused = join_with_pin(
        &joiner.identity,
        &joiner.store,
        &Policy::default(),
        &strict.address,
        "123456",
    )
    .await
    .unwrap_err();
    assert!(refused.to_string().contains("turned off"), "{refused}");

    let open = station(PeerLimits {
        pin: true,
        ..PeerLimits::default()
    })
    .await;
    let shown = open.service.desk().show_pin().unwrap();
    let right = shown.pin.as_str().to_owned();
    let wrong = if right == "000000" {
        "000001"
    } else {
        "000000"
    };
    let refused = join_with_pin(
        &joiner.identity,
        &joiner.store,
        &Policy::default(),
        &open.address,
        wrong,
    )
    .await
    .unwrap_err();
    assert!(refused.to_string().contains("refused"), "{refused}");
    assert!(!open.store.is_accepted(&joiner.identity.fingerprint()));
    // One try by default: the right PIN now finds none left.
    let spent = join_with_pin(
        &joiner.identity,
        &joiner.store,
        &Policy::default(),
        &open.address,
        &right,
    )
    .await
    .unwrap_err();
    assert!(spent.to_string().contains("refused"), "{spent}");
    assert!(!open.store.is_accepted(&joiner.identity.fingerprint()));

    // A fresh PIN, typed right, pairs.
    let fresh = open.service.desk().show_pin().unwrap();
    let joined = join_with_pin(
        &joiner.identity,
        &joiner.store,
        &Policy::default(),
        &open.address,
        fresh.pin.as_str(),
    )
    .await
    .unwrap();
    assert_eq!(joined.mode, "PIN");
    assert!(open.store.is_accepted(&joiner.identity.fingerprint()));
    assert!(joiner.store.is_accepted(&open.identity.fingerprint()));
}

#[tokio::test]
async fn a_pairing_connection_cannot_carry_ai6_station_1_and_an_unknown_key_cannot_use_its_alpn() {
    let inviter = station(PeerLimits::default()).await;
    let stranger = station(PeerLimits::default()).await;
    // The strict protocol admits no certificate nobody accepted, even one that proves its key
    // and offers the right ALPN; only the pairing ALPN does, and it carries only pairing.
    let built = identity::client_config(
        &stranger.identity,
        &inviter.identity.fingerprint(),
        &Policy::default(),
    )
    .unwrap();
    let stream = TcpStream::connect(&inviter.address).await.unwrap();
    let dialed = dial(Arc::new(built.config), stream).await;
    let said = match dialed {
        Ok((mut tls, _)) => {
            let mut said = Vec::new();
            let _ = tls.read_to_end(&mut said).await;
            said
        }
        Err(_) => Vec::new(),
    };
    assert!(
        said.is_empty(),
        "no ai6-station/1 for a Station nobody accepted"
    );
}

#[test]
fn a_link_reads_back_as_it_was_written_and_never_shows_its_secret() {
    let identity = Identity::generate().unwrap();
    let link = JoinLink {
        inviter: identity.fingerprint(),
        secret: Some(std::array::from_fn(|index| {
            u8::try_from(index * 8 + 1).unwrap()
        })),
        address: Some("10.1.2.3:7443".to_owned()),
    };
    let text = link.to_string();
    assert!(text.starts_with("ai6-join:sha256:"), "{text}");
    assert!(text.ends_with("@10.1.2.3:7443"), "{text}");
    assert_eq!(JoinLink::parse(&text).unwrap(), link);
    assert!(
        !format!("{link:?}").contains(text.split('/').nth(1).unwrap().split('@').next().unwrap())
    );

    // With no secret the link is a request for approval.
    let open = JoinLink {
        secret: None,
        ..link.clone()
    };
    let text = open.to_string();
    assert!(!text.contains('/'), "{text}");
    assert_eq!(JoinLink::parse(&text).unwrap(), open);

    for bad in [
        "sha256:abc",
        "ai6-join:",
        "ai6-join:sha256:zz",
        &format!("ai6-join:{}/short", identity.fingerprint()),
        &format!("ai6-join:{}@", identity.fingerprint()),
    ] {
        assert!(JoinLink::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn base32_round_trips_every_length() {
    for length in 0..=40_u8 {
        let bytes: Vec<u8> = (0..length)
            .map(|index| index.wrapping_mul(37).wrapping_add(11))
            .collect();
        assert_eq!(unbase32(&base32(&bytes)).unwrap(), bytes, "{length}");
    }
    assert!(unbase32("A=").is_none());
    assert!(unbase32("AB").is_none(), "leftover bits are not zero");
    assert_eq!(base32(&[0xff; 32]).len(), 52);
}

#[test]
fn the_settings_are_strict_by_default_and_every_weakening_is_reported() {
    let strict = PeerLimits::default();
    let options = pairing_options(&strict).unwrap();
    assert!(options.invitation && options.device && !options.pin && !options.pin_shown);
    assert!(strict.weakenings().is_empty());

    let loose = PeerLimits {
        pin: true,
        pin_attempts: 5,
        pin_ttl: TimeLimit::UNBOUNDED,
        device_ttl: TimeLimit::secs(86_400),
        ..PeerLimits::default()
    };
    let weakened = loose.weakenings().join("\n");
    for expected in [
        "pin = true",
        "pin_attempts 5",
        "pin_ttl none",
        "device_ttl 86400",
    ] {
        assert!(weakened.contains(expected), "{expected}: {weakened}");
    }
    assert!(pairing_options(&loose).unwrap().pin);
    assert!(
        pairing_options(&PeerLimits {
            pin_ttl: TimeLimit::secs(0),
            ..PeerLimits::default()
        })
        .is_err()
    );
    // Turning a mode off is stricter and not a weakening.
    assert!(
        PeerLimits {
            invitation: false,
            ..PeerLimits::default()
        }
        .weakenings()
        .is_empty()
    );
}

#[tokio::test]
async fn the_internal_routes_show_a_pin_and_decide_a_device_at_the_desk() {
    let open = station(PeerLimits {
        pin: true,
        ..PeerLimits::default()
    })
    .await;
    let router = routes::routes::<()>(open.service.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api: SocketAddr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await });
    let call = move |method: &'static str, path: String| {
        tokio::task::spawn_blocking(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .build()
                .into();
            let url = format!("http://{api}{path}");
            let mut response = match method {
                "GET" => agent.get(&url).call(),
                "DELETE" => agent.delete(&url).call(),
                _ => agent.post(&url).send_empty(),
            }
            .unwrap();
            let status = response.status().as_u16();
            let body: serde_json::Value = response
                .body_mut()
                .read_json()
                .unwrap_or(serde_json::Value::Null);
            (status, body)
        })
    };

    let (status, shown) = call("POST", "/internal/pairing/pin".to_owned())
        .await
        .unwrap();
    assert_eq!(status, 200);
    let pin = shown["pin"].as_str().unwrap().to_owned();
    let (_, listed) = call("GET", "/internal/pairing".to_owned()).await.unwrap();
    assert_eq!(listed["pin"]["pin"], pin.as_str());
    assert_eq!(listed["options"]["pin"], true);
    let mut replies = String::new();
    for (name, body) in [("show", &shown), ("status", &listed)] {
        replies.push_str(&format!(
            "== {name}
{}
",
            serde_json::to_string_pretty(body)
                .unwrap()
                .replace(&pin, "<pin>")
        ));
    }
    let (status, _) = call("DELETE", "/internal/pairing/pin".to_owned())
        .await
        .unwrap();
    assert_eq!(status, 204);
    let (_, listed) = call("GET", "/internal/pairing".to_owned()).await.unwrap();
    assert!(listed["pin"].is_null());
    replies.push_str(&format!(
        "== cleared
{}
",
        serde_json::to_string_pretty(&listed).unwrap()
    ));
    crate::golden::check(
        "pairing_routes.txt",
        &crate::golden::mask(&replies, &["id", "listen", "expires"]),
    );

    // A code nobody shows is no one.
    let (status, _) = call("GET", "/internal/pairing/devices/BCDFGHJK".to_owned())
        .await
        .unwrap();
    assert_eq!(status, 404);
    let (status, _) = call(
        "POST",
        "/internal/pairing/devices/BCDFGHJK/approve".to_owned(),
    )
    .await
    .unwrap();
    assert_eq!(status, 404);

    // With PIN pairing off the route says how to turn it on.
    let strict = station(PeerLimits::default()).await;
    let router = routes::routes::<()>(strict.service.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api2 = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await });
    let (status, body) = tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let mut response = agent
            .post(&format!("http://{api2}/internal/pairing/pin"))
            .send_empty()
            .unwrap();
        let status = response.status().as_u16();
        let body = response.body_mut().read_to_string().unwrap_or_default();
        (status, body)
    })
    .await
    .unwrap();
    assert_eq!(status, 409);
    assert!(body.contains("station"), "{body}");
    drop((strict.dir, open.dir));
}

#[tokio::test]
async fn pairing_settings_apply_live_and_restart_the_listener_only_when_needed() {
    let inviter = station(PeerLimits::default()).await;
    let joiner = station(PeerLimits::default()).await;
    assert_eq!(inviter.service.restarts(), 0);

    // Changing handshake_timeout takes effect on the next connection without restarting the listener.
    let short_handshake = PeerLimits {
        handshake_timeout: Seconds(Duration::from_millis(50)),
        ..PeerLimits::default()
    };
    assert!(
        !inviter.service.apply(&short_handshake).unwrap(),
        "handshake_timeout needs no listener restart"
    );
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(inviter.service.restarts(), 0);
    let mut idle = TcpStream::connect(&inviter.address).await.unwrap();
    let mut buf = [0_u8; 16];
    let closed = tokio::time::timeout(Duration::from_secs(2), idle.read(&mut buf))
        .await
        .expect("the 50 ms handshake timeout closes an idle socket")
        .unwrap_or(0);
    assert_eq!(closed, 0);

    // Turning PIN on restarts the listener loop itself and accepts join_with_pin on the same port.
    let with_pin = PeerLimits {
        pin: true,
        ..short_handshake.clone()
    };
    assert!(inviter.service.apply(&with_pin).unwrap());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while inviter.service.restarts() < 1 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(inviter.service.restarts(), 1);
    let shown = inviter.service.desk().show_pin().unwrap();
    let joined = join_with_pin(
        &joiner.identity,
        &joiner.store,
        &Policy::default(),
        &inviter.address,
        shown.pin.as_str(),
    )
    .await
    .unwrap();
    assert_eq!(joined.mode, "PIN");

    // Changing max_connections restarts the listener loop and bounds concurrent handshakes.
    let one_conn = PeerLimits {
        max_connections: 1,
        handshake_timeout: Seconds(Duration::from_secs(2)),
        ..with_pin
    };
    assert!(inviter.service.apply(&one_conn).unwrap());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while inviter.service.restarts() < 2 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(inviter.service.restarts(), 2);
    let _held = TcpStream::connect(&inviter.address).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let second = TcpStream::connect(&inviter.address).await.unwrap();
    let mut second_buf = [0_u8; 16];
    let second_read = tokio::time::timeout(
        Duration::from_secs(1),
        tokio::io::AsyncReadExt::read(&mut { second }, &mut second_buf),
    )
    .await
    .expect("a connection past max_connections is closed unanswered")
    .unwrap_or(0);
    assert_eq!(second_read, 0);
}

#[tokio::test]
async fn the_operator_service_methods_never_leak_shown_pins_in_status_and_enforce_policy() {
    let strict = station(PeerLimits::default()).await;
    tokio::time::timeout(Duration::from_secs(2), async {
        while strict.service.listen().port() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the peer service should report its bound address");
    let status = strict.service.status_wire("station-1", Vec::new());
    assert!(status.listening);
    assert_eq!(status.station_id, "station-1");
    assert!(status.options.invitation && status.options.device && !status.options.pin);
    assert!(status.pin.is_none());
    assert!(strict.service.show_pin("station-1").is_err());
    assert!(strict.service.submit_code(None, "123456").is_err());

    let no_invite = station(PeerLimits {
        invitation: false,
        pin: true,
        ..PeerLimits::default()
    })
    .await;
    assert_eq!(
        no_invite
            .service
            .invite(1, Duration::from_secs(60), "lab", None)
            .unwrap_err()
            .0,
        409
    );

    let shown = no_invite.service.show_pin("station-1").unwrap();
    let pin_status = no_invite
        .service
        .status_wire("station-1", vec!["pin = true".to_owned()]);
    assert_eq!(pin_status.peers_weakened, vec!["pin = true"]);
    assert!(pin_status.pin.is_some());
    let status_json = serde_json::to_string(&pin_status).unwrap();
    assert!(
        !status_json.contains(&shown.pin),
        "pairing status must omit the shown PIN"
    );
    no_invite.service.clear_pin();
    assert!(
        no_invite
            .service
            .status_wire("station-1", Vec::new())
            .pin
            .is_none()
    );

    // Requests exceeding strict invitation_uses (1) or invitation_ttl (24h) are refused naming
    // the limit, while bounds raised via apply() take effect immediately.
    let too_many = strict
        .service
        .invite(2, Duration::from_secs(300), "enroll-test", None)
        .unwrap_err();
    assert_eq!(too_many.0, 400);
    assert!(
        too_many.1.contains("station.peers.invitation_uses"),
        "{too_many:?}"
    );
    let too_long = strict
        .service
        .invite(
            1,
            Duration::from_secs(24 * 60 * 60 + 1),
            "enroll-test",
            None,
        )
        .unwrap_err();
    assert_eq!(too_long.0, 400);
    assert!(
        too_long.1.contains("station.peers.invitation_ttl"),
        "{too_long:?}"
    );

    // Creating an invitation via PeerService mints a link carrying its bound listener address.
    let (id, link) = strict
        .service
        .invite(1, Duration::from_secs(300), "enroll-test", None)
        .unwrap();
    assert!(!id.is_empty());
    assert!(link.secret.is_some());
    let joiner = station(PeerLimits::default()).await;
    let joined = join_by(&joiner, &link).await.unwrap();
    assert_eq!(joined.peer, strict.identity.fingerprint());
    assert!(strict.store.is_accepted(&joiner.identity.fingerprint()));

    let raised = PeerLimits {
        invitation_uses: crate::bounds::Limit::at(3),
        invitation_ttl: TimeLimit::secs(7 * 24 * 60 * 60),
        ..PeerLimits::default()
    };
    strict.service.apply(&raised).unwrap();
    let (raised_id, _) = strict
        .service
        .invite(3, Duration::from_secs(48 * 60 * 60), "raised", None)
        .unwrap();
    assert!(!raised_id.is_empty());
}
