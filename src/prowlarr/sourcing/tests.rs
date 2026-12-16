use std::sync::Arc;

use lemonfiber_fixtures::http::{Answer, Fake};
use lemonfiber_ports::http::Method;
use lemonfiber_ports::service::{
    AddsIndexers, Failure, Feeding, IndexerAdded, TorznabFeed, TorznabIndexer,
};
use serde_json::{json, Value};

use super::{split, Prowlarr};

const TAGS: &str = r#"[{"id":1,"label":"movies"},{"id":4,"label":"lemonfiber-source"}]"#;

const PROFILES: &str = r#"[{"id":3,"name":"Automatic"},{"id":1,"name":"Standard"}]"#;

const NAMED: &str = "lemonfiber: sourcing/trackarr";

fn prowlarr(fake: &Arc<Fake>) -> Prowlarr {
    Prowlarr::new(
        fake.clone(),
        "http://prowlarr:9696",
        Arc::new("prowlarr-key".to_owned()),
    )
}

fn indexer(dry_run: bool) -> TorznabIndexer {
    TorznabIndexer {
        dry_run,
        name: NAMED.to_owned(),
        url: "http://trackarr:7337/torznab/api".to_owned(),
        api_key: "the-sources-key".to_owned(),
        categories: vec![2000, 5000],
        tag: "lemonfiber-source".to_owned(),
        rekey: false,
    }
}

fn held(name: &str, implementation: &str, tags: &[i64], path: &str) -> String {
    json!([{
        "id": 7,
        "name": name,
        "enable": true,
        "protocol": "torrent",
        "implementation": implementation,
        "appProfileId": 1,
        "tags": tags,
        "fields": [
            { "name": "baseUrl", "value": "http://trackarr:7337", "order": 0 },
            { "name": "apiPath", "value": path, "order": 1 },
            { "name": "apiKey", "value": "********", "order": 2 },
        ],
    }])
    .to_string()
}

fn holding(indexers: &str) -> Arc<Fake> {
    Fake::by_route(vec![
        (
            Method::Get,
            "/indexer",
            Answer::reply(200, indexers.to_owned()),
        ),
        (Method::Put, "/indexer/7", Answer::reply(202, "{}")),
        (Method::Post, "/indexer", Answer::reply(201, "{}")),
        (Method::Get, "/tag", Answer::reply(200, TAGS)),
        (Method::Get, "/appprofile", Answer::reply(200, PROFILES)),
    ])
}

fn written(fake: &Fake) -> Vec<(Method, String, Value)> {
    fake.requests()
        .into_iter()
        .filter(|request| request.method != Method::Get)
        .map(|request| {
            (
                request.method,
                request.url,
                request
                    .body
                    .and_then(|body| serde_json::from_str(&body).ok())
                    .unwrap_or_default(),
            )
        })
        .collect()
}

fn the_write(fake: &Fake) -> Option<(Method, String, Value)> {
    let mut writes = written(fake);
    (writes.len() == 1).then(|| writes.remove(0))
}

fn told<'a>(body: &'a Value, name: &str) -> Option<&'a str> {
    body.get("fields")?
        .as_array()?
        .iter()
        .find(|field| field.get("name").and_then(Value::as_str) == Some(name))?
        .get("value")?
        .as_str()
}

#[tokio::test]
async fn each_enabled_torrent_indexer_is_a_feed_prowlarr_serves_under_its_own_key() {
    let fake = Fake::by_path(vec![(
        "/indexer",
        Answer::reply(
            200,
            r#"[
              {"id":2,"name":"Nyaa","enable":true,"protocol":"torrent"},
              {"id":3,"name":"Off","enable":false,"protocol":"torrent"},
              {"id":4,"name":"NZBgeek","enable":true,"protocol":"usenet"}
            ]"#,
        ),
    )]);

    let feeds = prowlarr(&fake).feeds().await;

    assert_eq!(
        feeds.ok(),
        Some(vec![TorznabFeed {
            name: "Nyaa".to_owned(),
            url: "http://prowlarr:9696/2/api".to_owned(),
            api_key: "prowlarr-key".to_owned(),
        }])
    );
}

#[tokio::test]
async fn a_new_indexer_is_added_under_the_tag_and_the_first_app_profile() {
    let fake = holding("[]");

    let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

    assert_eq!(added.ok(), Some(IndexerAdded::Added));
    let write = the_write(&fake);
    assert!(matches!(&write, Some((Method::Post, _, _))), "{write:?}");
    let url = write
        .as_ref()
        .map(|(_, url, _)| url.clone())
        .unwrap_or_default();
    let body = &write.map(|(_, _, body)| body).unwrap_or_default();
    assert!(url.ends_with("/api/v1/indexer"), "{url}");
    assert_eq!(body.get("name"), Some(&json!(NAMED)));
    assert_eq!(body.get("implementation"), Some(&json!("Torznab")));
    assert_eq!(body.get("appProfileId"), Some(&json!(1)));
    assert_eq!(body.get("tags"), Some(&json!([4])));
    assert_eq!(told(body, "baseUrl"), Some("http://trackarr:7337"));
    assert_eq!(told(body, "apiPath"), Some("/torznab/api"));
    assert_eq!(told(body, "apiKey"), Some("the-sources-key"));
}

#[tokio::test]
async fn a_rehearsal_writes_nothing_and_says_what_it_would_do() {
    let fake = holding("[]");
    assert_eq!(
        prowlarr(&fake).add_indexer(&indexer(true)).await.ok(),
        Some(IndexerAdded::Added)
    );

    let changing = holding(&held(NAMED, "Torznab", &[4], "/api"));
    assert_eq!(
        prowlarr(&changing).add_indexer(&indexer(true)).await.ok(),
        Some(IndexerAdded::Changed)
    );

    assert!(written(&fake).is_empty() && written(&changing).is_empty());
}

#[tokio::test]
async fn an_indexer_by_that_name_without_the_tag_is_left_as_it_is() {
    let fake = holding(&held(
        "LEMONFIBER: Sourcing/Trackarr",
        "Torznab",
        &[1],
        "/api",
    ));

    let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

    assert_eq!(added.ok(), Some(IndexerAdded::Untagged));
    assert!(written(&fake).is_empty());
}

#[tokio::test]
async fn an_indexer_held_as_it_was_given_is_unchanged_and_not_written() {
    let fake = holding(&held(NAMED, "Torznab", &[4], "/torznab/api"));

    let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

    assert_eq!(added.ok(), Some(IndexerAdded::Unchanged));
    assert!(written(&fake).is_empty());
}

#[tokio::test]
async fn an_indexer_held_as_it_was_given_is_rekeyed_where_asked_and_answered_changed() {
    let fake = holding(&held(NAMED, "Torznab", &[4], "/torznab/api"));
    let rekeyed = TorznabIndexer {
        rekey: true,
        ..indexer(false)
    };

    let added = prowlarr(&fake).add_indexer(&rekeyed).await;

    assert_eq!(added.ok(), Some(IndexerAdded::Changed));
    let write = the_write(&fake);
    assert!(matches!(&write, Some((Method::Put, _, _))), "{write:?}");
    let body = &write.map(|(_, _, body)| body).unwrap_or_default();
    assert_eq!(told(body, "apiKey"), Some("the-sources-key"));
    assert_eq!(told(body, "baseUrl"), Some("http://trackarr:7337"));
    assert_eq!(told(body, "apiPath"), Some("/torznab/api"));
}

#[tokio::test]
async fn a_rehearsed_rekey_writes_nothing_and_answers_changed() {
    let fake = holding(&held(NAMED, "Torznab", &[4], "/torznab/api"));
    let rekeyed = TorznabIndexer {
        rekey: true,
        ..indexer(true)
    };

    let added = prowlarr(&fake).add_indexer(&rekeyed).await;

    assert_eq!(added.ok(), Some(IndexerAdded::Changed));
    assert!(written(&fake).is_empty());
}

#[tokio::test]
async fn an_indexer_held_elsewhere_is_brought_to_what_it_is_given_keeping_the_rest() {
    let fake = holding(&held(NAMED, "Torznab", &[4], "/api"));

    let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

    assert_eq!(added.ok(), Some(IndexerAdded::Changed));
    let write = the_write(&fake);
    assert!(matches!(&write, Some((Method::Put, _, _))), "{write:?}");
    let url = write
        .as_ref()
        .map(|(_, url, _)| url.clone())
        .unwrap_or_default();
    let body = &write.map(|(_, _, body)| body).unwrap_or_default();
    assert!(url.ends_with("/api/v1/indexer/7"), "{url}");
    assert_eq!(told(body, "apiPath"), Some("/torznab/api"));
    assert_eq!(told(body, "apiKey"), Some("the-sources-key"));
    assert_eq!(body.get("appProfileId"), Some(&json!(1)));
    assert_eq!(body.pointer("/fields/0/order"), Some(&json!(0)), "{body}");
}

#[tokio::test]
async fn a_field_prowlarr_did_not_answer_is_told_it() {
    let fake = holding(
        &json!([{
            "id": 7, "name": NAMED, "implementation": "Torznab", "tags": [4], "fields": [],
        }])
        .to_string(),
    );

    assert_eq!(
        prowlarr(&fake).add_indexer(&indexer(false)).await.ok(),
        Some(IndexerAdded::Changed)
    );
    let write = the_write(&fake);
    let body = &write.map(|(_, _, body)| body).unwrap_or_default();
    assert_eq!(told(body, "baseUrl"), Some("http://trackarr:7337"));
}

#[tokio::test]
async fn an_indexer_under_the_tag_of_another_kind_is_refused() {
    let fake = holding(&held(NAMED, "Cardigann", &[4], "/api"));

    let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

    assert!(
        matches!(&added, Err(Failure::Refused { detail, .. }) if detail.contains("Cardigann")),
        "{added:?}"
    );
    assert!(written(&fake).is_empty());
}

#[tokio::test]
async fn a_prowlarr_holding_no_app_profile_adds_nothing_and_says_so() {
    let fake = Fake::by_route(vec![
        (Method::Get, "/indexer", Answer::reply(200, "[]")),
        (Method::Get, "/appprofile", Answer::reply(200, "[]")),
    ]);

    let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

    assert!(
        matches!(&added, Err(Failure::Refused { detail, .. }) if detail.contains("app profile")),
        "{added:?}"
    );
    assert!(written(&fake).is_empty());
}

#[tokio::test]
async fn an_address_prowlarr_cannot_be_told_is_refused_before_it_is_asked() {
    let fake = holding("[]");
    let mut asked = indexer(false);

    for url in [
        "ftp://trackarr/api",
        "http://",
        "http://trackarr:7337/api?t=caps",
        "trackarr",
    ] {
        url.clone_into(&mut asked.url);
        let added = prowlarr(&fake).add_indexer(&asked).await;
        assert!(
            matches!(&added, Err(Failure::Refused { detail, .. }) if detail.contains(url)),
            "{url}: {added:?}"
        );
    }
    assert!(fake.requests().is_empty());
}

#[test]
fn an_address_is_its_base_and_the_path_of_its_api() {
    assert_eq!(
        split("https://trackarr:7337/torznab/api/"),
        Some(("https://trackarr:7337", "/torznab/api"))
    );
    assert_eq!(
        split("http://trackarr:7337"),
        Some(("http://trackarr:7337", "/api"))
    );
    assert_eq!(
        split("http://trackarr:7337/"),
        Some(("http://trackarr:7337", "/api"))
    );
}
