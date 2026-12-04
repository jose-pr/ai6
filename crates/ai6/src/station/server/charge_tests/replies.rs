//! What the area tools of a charge answer, recorded byte for byte: the board, one Mission's
//! state, and each act that settles, withdraws, retries, cancels, wakes or notifies.

use serde_json::json;

use super::keep::{seed, seed_dark};
use super::station::{M_CHARGE, kit, names_of};
use super::*;
use crate::directorates::m::charges::ChargeScope;
use crate::directorates::m::mission::MissionState;
use crate::directorates::m::reports::ReportFiling;
use crate::directorates::registry::store::Brief;
use crate::station::server::charges::keep::AreaDesk;
use crate::station::server::head_of_station::tests::{lease_mission, start};

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(work).await.unwrap()
}

/// `reply` with the text between `"id":"` and the next quote hidden: a generator sets it.
fn without_id(reply: &str) -> String {
    match reply.split_once("\"id\":\"") {
        Some((head, rest)) => match rest.split_once('"') {
            Some((_, tail)) => format!("{head}\"id\":\"<id>\"{tail}"),
            None => reply.to_owned(),
        },
        None => reply.to_owned(),
    }
}

/// What the clock sets, hidden.
fn shown(board: &str) -> String {
    crate::golden::calm(&crate::golden::mask(
        board,
        &["since", "last_wake", "stuck_for_secs"],
    ))
}

fn line(name: &str, reply: Result<String, String>) -> String {
    match reply {
        Ok(reply) => format!("== {name}\n{}\n", without_id(&reply)),
        Err(error) => format!("== {name} refused\n{error}\n"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_area_tools_answer_as_recorded() {
    let _only = M_CHARGE.lock().await;
    let root = tempfile::tempdir().unwrap();
    let (tag, station) = ("g2", "stn-g2");
    let state = kit(
        root.path(),
        tag,
        station,
        ("stuck_run_lost_after = 0\n", true),
        "",
    );
    charges::tend(&state, true, true).await;
    let operation = names_of(tag);
    let station_scope = format!("station:{station}");

    seed(&state, &operation, station, "lost-g2", "lost");
    seed(&state, &operation, station, "ver-g2", "verifying");
    let queued: Brief = serde_json::from_value(json!({
        "title": "work", "id": "queued-g2", "source": "test", "operation": operation,
    }))
    .unwrap();
    state.intake.submit_brief(&queued).unwrap();
    // A Mission whose brief another Station holds under a live lease, with its Run working.
    let running: Brief = serde_json::from_value(json!({
        "title": "work", "id": "running-g2", "source": "test", "operation": operation,
    }))
    .unwrap();
    state.intake.submit_brief(&running).unwrap();
    let meta = crate::LeaseMeta {
        mission_id: Some(running.key()),
        operation: Some(operation.clone()),
        ..crate::LeaseMeta::default()
    };
    state
        .intake
        .claim_with_lease(
            Some(&running.key()),
            "elsewhere",
            Duration::from_secs(600),
            meta,
        )
        .unwrap()
        .expect("the brief is claimed");
    seed(&state, &operation, "elsewhere", &running.key(), "working");
    let settled = seed_dark(&state, &operation, "dark-g2");
    let retried = seed_dark(&state, &operation, "dark2-g2");

    let own = AreaDesk::new(
        state.clone(),
        ChargeScope::Operation(operation.clone()),
        format!("k{tag}"),
    );
    let stationed = AreaDesk::new(
        state.clone(),
        ChargeScope::Station(station.to_owned()),
        format!("s{tag}"),
    );
    let all = AreaDesk::new(state.clone(), ChargeScope::M, format!("m{tag}"));
    let mut text = String::new();
    for (name, desk) in [("operation", &own), ("station", &stationed), ("m", &all)] {
        let reading = desk.clone();
        let board = blocking(move || reading.board(None, None)).await;
        text.push_str(&line(
            &format!("board of {name}"),
            board.map(|board| shown(&board)),
        ));
    }
    let (reading, wanted) = (own.clone(), operation.clone());
    let narrowed = blocking(move || reading.board(Some("working"), Some(&wanted))).await;
    text.push_str(&line(
        "board of one state",
        narrowed.map(|board| shown(&board)),
    ));
    let reading = stationed.clone();
    let detail = blocking(move || reading.state_of("lost-g2")).await;
    text.push_str(&line("state", detail.map(|board| shown(&board))));

    let acting = own.clone();
    let reply = blocking(move || acting.settle(&settled, "failed", "gave up")).await;
    text.push_str(&line("settle failed", reply));
    let acting = own.clone();
    let reply = blocking(move || acting.settle("lost-g2", "stalled", "no word")).await;
    text.push_str(&line("settle stalled", reply));
    text.push_str(&line(
        "cancel queued",
        own.cancel(&queued.key(), "no longer wanted").await,
    ));
    text.push_str(&line(
        "cancel running",
        own.cancel(&running.key(), "no longer wanted").await,
    ));
    text.push_str(&line("retry dark", own.retry(&retried, None).await));

    let waking = own.clone();
    let reply = blocking(move || waking.wake(&station_scope, None, None)).await;
    text.push_str(&line("wake", reply));
    let filing: ReportFiling = serde_json::from_value(json!({
        "title": "A thing to know", "text": "details", "kind": "note", "severity": "info",
    }))
    .unwrap();
    let filing_desk = own.clone();
    let reply = blocking(move || filing_desk.notify(filing, Some("run-1".to_owned()))).await;
    text.push_str(&line("notify", reply));

    // A Mission this Station holds is cancelled through the control the Station applies.
    lease_mission(&state, &operation, "held-g2");
    start(&state, "held-g2").await;
    state
        .missions
        .lock()
        .unwrap()
        .transition("held-g2", MissionState::Working)
        .unwrap();
    text.push_str(&line(
        "cancel held",
        own.cancel("held-g2", "no longer wanted").await,
    ));
    state.stopping.store(true, Ordering::Release);
    charges::close_all(&state).await;
    crate::golden::check("charge_area_replies.txt", &text);
}
