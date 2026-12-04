//! Live reports: an A2UI surface bound to a page's read-only feeds, which the app draws and
//! refreshes with no script. The feed is read as whoever opens the report.

use super::*;

/// `messages` of a surface: the root, and one text that reads `/feeds/missions`.
fn missions_surface() -> Value {
    surface_of("missions")
}

/// A surface whose one text reads feed `name`.
fn surface_of(name: &str) -> Value {
    json!({"messages": [
        {"version": "1.0", "createSurface": {"surfaceId": "live", "catalogId": views::CATALOG_ID}},
        {"version": "1.0", "updateComponents": {"surfaceId": "live", "components": [
            {"id": "root", "component": "Ai6View", "title": "Missions", "children": ["b0"]},
            {"id": "b0", "component": "Ai6Text",
             "markdown": {"@call": "formatString", "args": {"value": format!("Reads: ${{/feeds/{name}}}")}}},
        ]}},
    ]})
}

/// The feed `missions`, as the dashboards of the other tests declare it.
fn missions_feed() -> Value {
    json!({"name": "missions", "tool": "missions", "input": {"operation_id": "G"}})
}

/// A feed of one Mission, which a person who may not read the Operation is refused.
fn mission_feed() -> Value {
    json!({"name": "mission", "tool": "mission",
           "input": {"operation_id": "G", "mission_id": "mission-g"}})
}

fn live_page(surface: Value, feeds: Value) -> Value {
    json!({"kind": "live", "title": "Board", "surface": surface, "feeds": feeds})
}

/// `GET url` as `bearer`: the status and the JSON body.
async fn read(url: String, bearer: &str) -> (StatusCode, Value) {
    let response = reqwest::Client::new()
        .get(url)
        .bearer_auth(bearer)
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body = response.text().await.unwrap();
    (
        status,
        serde_json::from_str(&body).unwrap_or(Value::String(body)),
    )
}

async fn publish_live(served: &Served, input: Value) -> Value {
    let (_app, job) = accepted(served, &served.operator, "Make a live report.").await;
    publish(served, &job.mcp_token, input).await
}

#[tokio::test]
async fn live_a_report_reads_its_feed_again_when_the_data_changes() {
    let served = served(AssistantConfig::default()).await;
    let published = publish_live(
        &served,
        live_page(missions_surface(), json!([missions_feed()])),
    )
    .await;
    let id = published_id(&published);

    // It is a page of its own kind, listed with the feeds it reads.
    let (status, listed) = read(format!("{}/v1/user/pages", served.base), &served.operator).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed[0]["kind"], "live", "{listed}");
    assert_eq!(listed[0]["feeds"], json!(["missions"]), "{listed}");

    // The app gets the surface and where each feed goes in its data model.
    let (status, report) = read(
        format!("{}/v1/user/pages/{id}/surface", served.base),
        &served.operator,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(
        report["feeds"],
        json!([{"name": "missions", "path": "/feeds/missions"}])
    );
    assert_eq!(report["refresh_seconds"], 30);
    assert_eq!(report["allow_feeds"], false);
    assert_eq!(
        report["view"]["messages"][0]["createSurface"]["catalogId"],
        views::CATALOG_ID
    );

    // A read answers what the viewer reads now, and a Mission that appears shows on the next.
    let feed = format!("{}/v1/user/pages/{id}/feeds/missions", served.base);
    let (status, before) = read(feed.clone(), &served.operator).await;
    assert_eq!(status, StatusCode::OK, "{before}");
    assert!(before["data"].to_string().contains("mission-g"), "{before}");
    assert!(
        !before["data"].to_string().contains("mission-h"),
        "{before}"
    );
    served
        .gateway
        .register_run(
            STATION_TOKEN,
            ai6_diptel::OperationId::new("G").unwrap(),
            ai6_diptel::MissionId::new("mission-h").unwrap(),
            ai6_diptel::RunId::new("run-h").unwrap(),
        )
        .await
        .unwrap();
    let (status, after) = read(feed, &served.operator).await;
    assert_eq!(status, StatusCode::OK, "{after}");
    assert!(after["data"].to_string().contains("mission-h"), "{after}");
    assert!(after["at"].as_f64() >= before["at"].as_f64());

    // A feed the page does not declare is no feed.
    let (status, _) = read(
        format!("{}/v1/user/pages/{id}/feeds/other", served.base),
        &served.operator,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Opening it is audited, as a browser's is.
    assert_eq!(audits(&served, "moneypenny.page.opened").len(), 1);
}

#[tokio::test]
async fn live_a_report_serves_no_script_and_no_file() {
    let served = served(AssistantConfig::default()).await;
    let id = published_id(
        &publish_live(
            &served,
            live_page(missions_surface(), json!([missions_feed()])),
        )
        .await,
    );
    // What is stored is the surface alone: no HTML, no script.
    let files: Vec<_> = std::fs::read_dir(served.pages_dir.join(&id).join("files"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(files, ["surface.json"]);

    // A browser that opens its address is told where it opens, in text nothing runs in.
    let url = frame_url(&served, &served.operator, &id, None).await;
    let (frame, cookie) = url.split_once('#').unwrap();
    let response = plain().get(&url).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let csp = response.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(
        csp.contains("default-src 'none'") && !csp.contains("allow-scripts"),
        "{csp}"
    );
    let body = response.text().await.unwrap();
    assert!(
        body.contains("Outer Office") && !body.contains("<script"),
        "{body}"
    );
    // Nor does it hand a view token, a file or a feed to a browser.
    let base = frame.split_once('?').map_or(frame, |(base, _)| base);
    for path in [
        "any/f/surface.json",
        "any/data/missions",
        "any/f/data/missions",
    ] {
        let response = plain()
            .get(format!("{base}{path}#{cookie}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn live_a_viewer_who_may_not_read_the_feed_gets_its_refusal_not_its_data() {
    let served = served(AssistantConfig::default()).await;
    let id = published_id(
        &publish_live(
            &served,
            live_page(surface_of("mission"), json!([mission_feed()])),
        )
        .await,
    );
    let surface = format!("{}/v1/user/pages/{id}/surface", served.base);
    let feed = format!("{}/v1/user/pages/{id}/feeds/mission", served.base);
    // Nobody but its person opens an unshared report.
    for bearer in [&served.member, &served.viewer, &served.admin] {
        assert_eq!(read(surface.clone(), bearer).await.0, StatusCode::NOT_FOUND);
        assert_eq!(read(feed.clone(), bearer).await.0, StatusCode::NOT_FOUND);
    }
    // Its person shares it with group ops, whose member holds no `mission.read` anywhere.
    let shared = reqwest::Client::new()
        .put(format!("{}/v1/user/pages/{id}/shares", served.base))
        .bearer_auth(&served.operator)
        .json(&json!({"subjects": ["group:ops"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(shared.status(), StatusCode::OK);

    // The report reads as its viewer, who is asked once to allow that.
    let (status, report) = read(surface.clone(), &served.member).await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["allow_feeds"], true);
    assert_eq!(report["shared_by"], "operator-007");
    let (status, asked) = read(feed.clone(), &served.member).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{asked}");
    assert_eq!(asked["confirm"], true, "{asked}");
    let allowed = reqwest::Client::new()
        .post(format!("{}/v1/user/pages/{id}/feeds/allow", served.base))
        .bearer_auth(&served.member)
        .send()
        .await
        .unwrap();
    assert_eq!(allowed.status(), StatusCode::NO_CONTENT);
    assert_eq!(audits(&served, "moneypenny.page.feeds_allowed").len(), 1);

    // Allowed, the member still gets the read's refusal, with none of the data the author sees.
    let (status, refused) = read(feed.clone(), &served.member).await;
    assert!(
        matches!(status, StatusCode::FORBIDDEN | StatusCode::NOT_FOUND),
        "{status}: {refused}"
    );
    assert!(refused["error"].is_string(), "{refused}");
    assert!(refused.get("data").is_none(), "{refused}");
    assert!(!refused.to_string().contains("mission-g"), "{refused}");
    let (status, theirs) = read(feed, &served.operator).await;
    assert_eq!(status, StatusCode::OK);
    assert!(theirs["data"].to_string().contains("mission-g"));
    // Someone it is not shared with stays out.
    assert_eq!(read(surface, &served.viewer).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn live_a_surface_that_reads_what_it_should_not_is_refused_naming_why() {
    let served = served(AssistantConfig::default()).await;
    let with = |components: Value, more: Vec<Value>| {
        let mut messages = vec![
            json!({"version": "1.0", "createSurface": {"surfaceId": "live", "catalogId": views::CATALOG_ID}}),
            json!({"version": "1.0", "updateComponents": {"surfaceId": "live", "components": components}}),
        ];
        messages.extend(more);
        json!({"messages": messages})
    };
    let text = |markdown: &str| {
        json!([
            {"id": "root", "component": "Ai6View", "children": ["b0"]},
            {"id": "b0", "component": "Ai6Text", "markdown": markdown},
        ])
    };
    let bound = |path: &str| {
        json!([
            {"id": "root", "component": "Ai6View", "children": ["b0"]},
            {"id": "b0", "component": "Ai6Text", "markdown": {"@path": path}},
        ])
    };
    let cases = [
        (
            "an undeclared feed",
            live_page(
                with(bound("/feeds/secret"), vec![]),
                json!([missions_feed()]),
            ),
            "does not declare",
        ),
        (
            "a declared feed nothing reads",
            live_page(with(text("static"), vec![]), json!([missions_feed()])),
            "nothing reads it",
        ),
        (
            "no feed at all",
            live_page(with(text("static"), vec![]), json!([])),
            "at least one feed",
        ),
        (
            "a write under /feeds",
            live_page(
                with(
                    bound("/feeds/missions"),
                    vec![json!({"version": "1.0", "updateDataModel":
                        {"surfaceId": "live", "path": "/feeds/missions", "value": "x"}})],
                ),
                json!([missions_feed()]),
            ),
            "gateway's to write",
        ),
        (
            "a form",
            live_page(
                with(
                    json!([
                        {"id": "root", "component": "Ai6View", "children": ["b0", "f0"]},
                        {"id": "b0", "component": "Ai6Text", "markdown": {"@path": "/feeds/missions"}},
                        {"id": "f0", "component": "Ai6Form", "tool": "propose_roster_edit", "title": "Edit",
                         "fixed": {"kind": "agents", "key": "008"},
                         "schema": {"type": "object", "properties": {"definition": {
                             "type": "object", "properties": {"priority": {"type": "integer"}},
                             "required": ["priority"]}}, "required": ["definition"]}},
                    ]),
                    vec![],
                ),
                json!([missions_feed()]),
            ),
            "is a form",
        ),
        (
            "no surface",
            json!({"kind": "live", "title": "Board", "feeds": [missions_feed()]}),
            "takes a surface",
        ),
        (
            "a file beside the surface",
            {
                let mut page = live_page(missions_surface(), json!([missions_feed()]));
                page["content"] = json!("<script>1</script>");
                page["format"] = json!("html");
                page
            },
            "give no path, content",
        ),
        (
            "a surface on a dashboard",
            json!({"kind": "dashboard", "title": "Board", "content": "<p>x</p>", "format": "html",
                   "surface": missions_surface()}),
            "only a live report is one",
        ),
        (
            "a feed the author may not read",
            live_page(
                missions_surface(),
                json!([{"name": "missions", "tool": "missions", "input": {"operation_id": "H"}}]),
            ),
            "may not read",
        ),
    ];
    let (_app, job) = accepted(&served, &served.operator, "Make live reports.").await;
    for (what, input, why) in cases {
        let refused = publish(&served, &job.mcp_token, input).await;
        assert_eq!(refused["isError"], true, "{what}: {refused}");
        assert!(said(&refused).contains(why), "{what}: {}", said(&refused));
    }
    assert!(page_dirs(&served).is_empty());
}

#[tokio::test]
async fn live_a_report_has_no_public_link() {
    let served = served(AssistantConfig::default()).await;
    let id = published_id(
        &publish_live(
            &served,
            live_page(missions_surface(), json!([missions_feed()])),
        )
        .await,
    );
    let response = reqwest::Client::new()
        .put(format!("{}/v1/user/pages/{id}/public", served.base))
        .bearer_auth(&served.operator)
        .json(&json!({"on": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(response.text().await.unwrap().contains("no public link"),);
}
