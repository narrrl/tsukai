//! The application's end of the socket.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use serde::Serialize;
use serde::de::DeserializeOwned;

use tsukai_core::chapters::Book;

use crate::server::{Address, Page};
use crate::{AddTorrent, Engine, EngineStatus, FeedEntry, TorrentInfo, TorrentStatus, Within};

pub struct EngineClient {
    http: reqwest::Client,
}

impl EngineClient {
    pub fn new(socket: &Path) -> Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .unix_socket(socket)
                .timeout(Duration::from_secs(150))
                .build()?,
        })
    }

    async fn read<T: DeserializeOwned>(request: reqwest::RequestBuilder) -> Result<T> {
        let response = request
            .send()
            .await
            .context("the download engine does not answer")?;
        if !response.status().is_success() {
            bail!("{}", response.text().await?);
        }
        Ok(response.json().await?)
    }

    async fn post<T: DeserializeOwned>(&self, path: &str, body: &impl Serialize) -> Result<T> {
        Self::read(self.http.post(format!("http://engine{path}")).json(body)).await
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        Self::read(self.http.get(format!("http://engine{path}"))).await
    }
}

#[async_trait]
impl Engine for EngineClient {
    async fn status(&self) -> Result<EngineStatus> {
        self.get("/status").await
    }

    async fn feed(&self, url: &str) -> Result<Vec<FeedEntry>> {
        let address = url.to_owned();
        self.post("/feed", &Address { address }).await
    }

    async fn listing(&self, url: &str, later: bool) -> Result<Vec<FeedEntry>> {
        let address = url.to_owned();
        self.post("/listing", &Page { address, later }).await
    }

    async fn inspect(&self, source: &str) -> Result<TorrentInfo> {
        let address = source.to_owned();
        self.post("/inspect", &Address { address }).await
    }

    async fn peek(&self, within: &Within) -> Result<Book> {
        self.post("/peek", within).await
    }

    async fn add(&self, torrent: &AddTorrent) -> Result<()> {
        self.post("/torrents", torrent).await
    }

    async fn torrents(&self) -> Result<Vec<TorrentStatus>> {
        self.get("/torrents").await
    }

    async fn remove(&self, info_hash: &str) -> Result<()> {
        Self::read(
            self.http
                .delete(format!("http://engine/torrents/{info_hash}")),
        )
        .await
    }
}
