//! The Torznab indexers Prowlarr is handed, each kept by its name under the tag the core
//! owns, and the Torznab feed Prowlarr serves for each enabled torrent indexer.
//!
//! Prowlarr answers an indexer's key masked, so an indexer whose address it already
//! holds as it was given is answered unchanged and its key is not told again, unless the
//! core asks for `rekey`, which writes the key over the one it holds.

use async_trait::async_trait;
use lemonfiber_ports::http::Method;
use lemonfiber_ports::service::{
    AddsIndexers, Failure, Feeding, IndexerAdded, TorznabFeed, TorznabIndexer,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::{Prowlarr, Tag, TAGS, THE_TAGS};

const INDEXERS: &str = "/indexer";

const THE_INDEXERS: &str = "the indexers";

const PROFILES: &str = "/appprofile";

const THE_PROFILES: &str = "the app profiles";

const IMPLEMENTATION: &str = "Torznab";

const CONFIG_CONTRACT: &str = "TorznabSettings";

const TORRENT: &str = "torrent";

const BASE_URL: &str = "baseUrl";

const API_PATH: &str = "apiPath";

const API_KEY: &str = "apiKey";

const API: &str = "/api";

const PRIORITY: u32 = 25;

const NO_PROFILE: &str = "Prowlarr holds no app profile to add an indexer under";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Held {
    id: i64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    enable: bool,
    #[serde(default)]
    protocol: String,
    #[serde(default)]
    implementation: String,
    #[serde(default)]
    tags: Vec<i64>,
    #[serde(default)]
    fields: Vec<Field>,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

#[derive(Deserialize, Serialize)]
struct Field {
    name: String,
    #[serde(default)]
    value: Value,
    #[serde(flatten)]
    rest: Map<String, Value>,
}

#[derive(Deserialize)]
struct Profile {
    id: i64,
}

impl Held {
    fn told(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|field| field.name == name)?
            .value
            .as_str()
    }

    fn tell(&mut self, name: &str, value: &str) {
        match self.fields.iter_mut().find(|field| field.name == name) {
            Some(field) => field.value = json!(value),
            None => self.fields.push(Field {
                name: name.to_owned(),
                value: json!(value),
                rest: Map::new(),
            }),
        }
    }
}

/// `url` as the base Prowlarr asks and the path of the API under it, or none where it is
/// not an HTTP address without a query.
fn split(url: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(scheme, "http" | "https") || rest.is_empty() || url.contains(['?', '#']) {
        return None;
    }
    let (base, path) = rest.find('/').map_or((url, ""), |at| {
        url.split_at(scheme.len() + "://".len() + at)
    });
    let path = path.trim_end_matches('/');
    Some((base, if path.is_empty() { API } else { path }))
}

#[async_trait]
impl Feeding for Prowlarr {
    async fn feeds(&self) -> Result<Vec<TorznabFeed>, Failure> {
        let held: Vec<Held> = self.servarr.read(INDEXERS, THE_INDEXERS).await?;
        let api_key = self.servarr.key()?;
        Ok(held
            .into_iter()
            .filter(|one| one.enable && one.protocol == TORRENT)
            .map(|one| TorznabFeed {
                url: self.servarr.endpoint().url(&format!("/{}{API}", one.id)),
                name: one.name,
                api_key: api_key.clone(),
            })
            .collect())
    }
}

#[async_trait]
impl AddsIndexers for Prowlarr {
    async fn add_indexer(&self, indexer: &TorznabIndexer) -> Result<IndexerAdded, Failure> {
        let (base, path) = split(&indexer.url).ok_or_else(|| {
            self.servarr.endpoint().refused(&format!(
                "{} is not an address Prowlarr asks a Torznab API at",
                indexer.url
            ))
        })?;
        let held: Vec<Held> = self.servarr.read(INDEXERS, THE_INDEXERS).await?;
        let Some(mut one) = held
            .into_iter()
            .find(|one| one.name.eq_ignore_ascii_case(&indexer.name))
        else {
            if !indexer.dry_run {
                self.add(indexer, base, path).await?;
            }
            return Ok(IndexerAdded::Added);
        };
        let tags: Vec<Tag> = self.servarr.read(TAGS, THE_TAGS).await?;
        if !tags
            .iter()
            .any(|tag| tag.label == indexer.tag && one.tags.contains(&tag.id))
        {
            return Ok(IndexerAdded::Untagged);
        }
        if one.implementation != IMPLEMENTATION {
            return Err(self.servarr.endpoint().refused(&format!(
                "Prowlarr holds {} as a {} indexer, which it does not turn into a Torznab one",
                one.name, one.implementation
            )));
        }
        if !indexer.rekey && one.told(BASE_URL) == Some(base) && one.told(API_PATH) == Some(path) {
            return Ok(IndexerAdded::Unchanged);
        }
        if !indexer.dry_run {
            one.tell(BASE_URL, base);
            one.tell(API_PATH, path);
            one.tell(API_KEY, &indexer.api_key);
            self.servarr
                .done(
                    Method::Put,
                    &format!("{INDEXERS}/{}", one.id),
                    Some(json!(one).to_string()),
                )
                .await?;
        }
        Ok(IndexerAdded::Changed)
    }
}

impl Prowlarr {
    async fn add(&self, indexer: &TorznabIndexer, base: &str, path: &str) -> Result<(), Failure> {
        let profiles: Vec<Profile> = self.servarr.read(PROFILES, THE_PROFILES).await?;
        let profile = profiles
            .iter()
            .map(|profile| profile.id)
            .min()
            .ok_or_else(|| self.servarr.endpoint().refused(NO_PROFILE))?;
        let tag = self.tagged(&indexer.tag).await?;
        let body = json!({
            "name": indexer.name,
            "implementation": IMPLEMENTATION,
            "configContract": CONFIG_CONTRACT,
            "protocol": TORRENT,
            "appProfileId": profile,
            "enable": true,
            "priority": PRIORITY,
            "fields": [
                { "name": BASE_URL, "value": base },
                { "name": API_PATH, "value": path },
                { "name": API_KEY, "value": indexer.api_key },
            ],
            "tags": [tag],
        });
        self.servarr
            .done(Method::Post, INDEXERS, Some(body.to_string()))
            .await
    }
}

#[cfg(test)]
mod tests;
