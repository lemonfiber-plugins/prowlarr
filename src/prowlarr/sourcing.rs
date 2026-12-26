//! The indexers Prowlarr is handed, a torrent one held as Torznab and a Usenet one as
//! Newznab, each kept by its name under the tag the core owns and taken back out by it,
//! and the Torznab feed Prowlarr serves for each enabled torrent indexer.
//!
//! Prowlarr answers an indexer's key masked, so an indexer whose address it already
//! holds as it was given is answered unchanged and its key is not told again, unless the
//! core asks for `rekey`, which writes the key over the one it holds. One that answers
//! with no release yet is held all the same (`saving`).

use async_trait::async_trait;
use lemonfiber_ports::http::Method;
use lemonfiber_ports::service::{
    AddsIndexers, Failure, Feeding, IndexerAdded, IndexerProtocol, IndexerRemoval, IndexerRemoved,
    RemovesIndexers, TorznabFeed, TorznabIndexer,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::{Prowlarr, Tag, TAGS, THE_TAGS};

mod saving;

use saving::UNFINISHED;

const INDEXERS: &str = "/indexer";

const THE_INDEXERS: &str = "the indexers";

const PROFILES: &str = "/appprofile";

const THE_PROFILES: &str = "the app profiles";

/// How Prowlarr holds an indexer of one protocol.
struct Kind {
    implementation: &'static str,
    config_contract: &'static str,
    protocol: &'static str,
}

const TORZNAB: Kind = Kind {
    implementation: "Torznab",
    config_contract: "TorznabSettings",
    protocol: "torrent",
};

const NEWZNAB: Kind = Kind {
    implementation: "Newznab",
    config_contract: "NewznabSettings",
    protocol: "usenet",
};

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

impl Kind {
    const fn of(protocol: IndexerProtocol) -> &'static Self {
        match protocol {
            IndexerProtocol::Torrent => &TORZNAB,
            IndexerProtocol::Usenet => &NEWZNAB,
        }
    }
}

impl Held {
    fn at(&self) -> String {
        format!("{INDEXERS}/{}", self.id)
    }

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
            .filter(|one| one.enable && one.protocol == TORZNAB.protocol)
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
        let kind = Kind::of(indexer.protocol);
        let (base, path) = split(&indexer.url).ok_or_else(|| {
            self.servarr.endpoint().refused(&format!(
                "{} is not an address Prowlarr asks a {} API at",
                indexer.url, kind.implementation
            ))
        })?;
        let Some(mut one) = self.named(&indexer.name).await? else {
            if !indexer.dry_run {
                self.add(indexer, kind, base, path).await?;
            }
            return Ok(IndexerAdded::Added);
        };
        if !self.carries(&one, &indexer.tag).await? {
            return Ok(IndexerAdded::Untagged);
        }
        if one.implementation != kind.implementation {
            return Err(self.servarr.endpoint().refused(&format!(
                "Prowlarr holds {} as a {} indexer, which it does not turn into a {} one",
                one.name, one.implementation, kind.implementation
            )));
        }
        if !indexer.rekey && one.told(BASE_URL) == Some(base) && one.told(API_PATH) == Some(path) {
            return Ok(IndexerAdded::Unchanged);
        }
        if !indexer.dry_run {
            if one.told(API_PATH) == Some(UNFINISHED) {
                one.enable = true;
            }
            one.tell(BASE_URL, base);
            one.tell(API_PATH, path);
            one.tell(API_KEY, &indexer.api_key);
            self.changed(&one).await?;
        }
        Ok(IndexerAdded::Changed)
    }
}

#[async_trait]
impl RemovesIndexers for Prowlarr {
    async fn remove_indexer(&self, removal: &IndexerRemoval) -> Result<IndexerRemoved, Failure> {
        let Some(one) = self.named(&removal.name).await? else {
            return Ok(IndexerRemoved::Absent);
        };
        if !self.carries(&one, &removal.tag).await? {
            return Ok(IndexerRemoved::Untagged);
        }
        if !removal.dry_run {
            self.servarr.done(Method::Delete, &one.at(), None).await?;
        }
        Ok(IndexerRemoved::Removed)
    }
}

impl Prowlarr {
    async fn named(&self, name: &str) -> Result<Option<Held>, Failure> {
        let held: Vec<Held> = self.servarr.read(INDEXERS, THE_INDEXERS).await?;
        Ok(held
            .into_iter()
            .find(|one| one.name.eq_ignore_ascii_case(name)))
    }

    async fn carries(&self, one: &Held, label: &str) -> Result<bool, Failure> {
        let tags: Vec<Tag> = self.servarr.read(TAGS, THE_TAGS).await?;
        Ok(tags
            .iter()
            .any(|tag| tag.label == label && one.tags.contains(&tag.id)))
    }

    async fn add(
        &self,
        indexer: &TorznabIndexer,
        kind: &Kind,
        base: &str,
        path: &str,
    ) -> Result<(), Failure> {
        let profiles: Vec<Profile> = self.servarr.read(PROFILES, THE_PROFILES).await?;
        let profile = profiles
            .iter()
            .map(|profile| profile.id)
            .min()
            .ok_or_else(|| self.servarr.endpoint().refused(NO_PROFILE))?;
        let tag = self.tagged(&indexer.tag).await?;
        let given = |path: &str, enable: bool| {
            json!({
                "name": indexer.name,
                "implementation": kind.implementation,
                "configContract": kind.config_contract,
                "protocol": kind.protocol,
                "appProfileId": profile,
                "enable": enable,
                "priority": PRIORITY,
                "fields": [
                    { "name": BASE_URL, "value": base },
                    { "name": API_PATH, "value": path },
                    { "name": API_KEY, "value": indexer.api_key },
                ],
                "tags": [tag],
            })
        };
        self.added(indexer, path, given).await
    }
}

#[cfg(test)]
mod tests;
