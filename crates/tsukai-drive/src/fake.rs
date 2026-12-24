//! A Drive in memory, which can be told to fail.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use parking_lot::Mutex;
use tsukai_core::release::Kind;
use tsukai_core::store::ScannedSeries;

use crate::{Drive, Entry, Quota, SignedOut, Volume, read_series};

#[derive(Default)]
struct State {
    nodes: BTreeMap<String, (Entry, Vec<u8>)>,
    trash: Vec<String>,
    next: u32,
    uploads: usize,
    failures: Vec<String>,
    signed_out: bool,
    stall: bool,
}

#[derive(Default)]
pub struct FakeDrive {
    state: Mutex<State>,
    stalled: tokio::sync::Notify,
}

impl FakeDrive {
    pub const ROOT: &str = "v~root";

    pub fn new() -> Self {
        let drive = Self::default();
        let root = Entry {
            uid: Self::ROOT.into(),
            parent: None,
            name: "My Files".into(),
            folder: true,
            size: 0,
        };
        drive
            .state
            .lock()
            .nodes
            .insert(Self::ROOT.into(), (root, Vec::new()));
        drive
    }

    /// Let the next call of `operation` fail, before it does anything.
    pub fn fail_next(&self, operation: &str) {
        self.state.lock().failures.push(operation.into());
    }

    /// Let uploads begin and never end.
    pub fn stall_uploads(&self, stall: bool) {
        self.state.lock().stall = stall;
    }

    /// Wait until an upload has begun that is held up.
    pub async fn stalled(&self) {
        self.stalled.notified().await;
    }

    pub fn sign_out(&self, out: bool) {
        self.state.lock().signed_out = out;
    }

    pub fn uploads(&self) -> usize {
        self.state.lock().uploads
    }

    pub fn trashed(&self) -> Vec<String> {
        self.state.lock().trash.clone()
    }

    pub fn content(&self, uid: &str) -> Vec<u8> {
        self.state.lock().nodes[uid].1.clone()
    }

    /// Every path, folders with a slash at the end.
    pub fn paths(&self) -> Vec<String> {
        let state = self.state.lock();
        let mut paths: Vec<_> = state
            .nodes
            .values()
            .filter(|(entry, _)| entry.parent.is_some())
            .map(|(entry, _)| {
                let mut path = entry.name.clone();
                if entry.folder {
                    path.push('/');
                }
                let mut at = entry.parent.as_deref();
                while let Some((parent, _)) = at.and_then(|uid| state.nodes.get(uid)) {
                    if parent.parent.is_some() {
                        path = format!("{}/{path}", parent.name);
                    }
                    at = parent.parent.as_deref();
                }
                path
            })
            .collect();
        paths.sort();
        paths
    }

    fn enter(&self, operation: &str) -> Result<parking_lot::MutexGuard<'_, State>> {
        let mut state = self.state.lock();
        if state.signed_out {
            return Err(SignedOut.into());
        }
        if let Some(at) = state.failures.iter().position(|name| name == operation) {
            state.failures.remove(at);
            bail!("{operation} was told to fail");
        }
        Ok(state)
    }
}

impl State {
    fn add(&mut self, parent: &str, name: &str, folder: bool, body: Vec<u8>) -> Result<String> {
        if !self.nodes.contains_key(parent) {
            bail!("the folder is gone");
        }
        if self
            .nodes
            .values()
            .any(|(entry, _)| entry.parent.as_deref() == Some(parent) && entry.name == name)
        {
            bail!("the name is taken");
        }
        self.next += 1;
        let uid = format!("v~{:04}", self.next);
        let entry = Entry {
            uid: uid.clone(),
            parent: Some(parent.into()),
            name: name.into(),
            folder,
            size: body.len() as u64,
        };
        self.nodes.insert(uid.clone(), (entry, body));
        Ok(uid)
    }

    fn get(&mut self, uid: &str) -> Result<&mut (Entry, Vec<u8>)> {
        self.nodes.get_mut(uid).context("no such node")
    }
}

#[async_trait]
impl Drive for FakeDrive {
    async fn volumes(&self) -> Result<Vec<Volume>> {
        drop(self.enter("volumes")?);
        Ok(vec![Volume {
            uid: Self::ROOT.into(),
            name: "My Files".into(),
            device: false,
        }])
    }

    async fn quota(&self) -> Result<Quota> {
        drop(self.enter("quota")?);
        Ok(Quota {
            used: 1,
            total: 1 << 40,
        })
    }

    async fn entry(&self, uid: &str) -> Result<Option<Entry>> {
        let state = self.enter("entry")?;
        Ok(state.nodes.get(uid).map(|(entry, _)| entry.clone()))
    }

    async fn children(&self, folder: &str) -> Result<Vec<Entry>> {
        let state = self.enter("children")?;
        Ok(state
            .nodes
            .values()
            .filter(|(entry, _)| entry.parent.as_deref() == Some(folder))
            .map(|(entry, _)| Entry {
                // Encrypted, a file is a little larger.
                size: entry.size + u64::from(!entry.folder),
                ..entry.clone()
            })
            .collect())
    }

    async fn create_folder(&self, parent: &str, name: &str) -> Result<String> {
        self.enter("create_folder")?
            .add(parent, name, true, Vec::new())
    }

    async fn read(&self, uid: &str, offset: u64, length: u64) -> Result<Vec<u8>> {
        let mut state = self.enter("read")?;
        let body = &state.get(uid)?.1;
        let start = body.len().min(offset as usize);
        let end = body.len().min(start.saturating_add(length as usize));
        Ok(body[start..end].to_vec())
    }

    async fn upload(&self, parent: &str, name: &str, from: &Path) -> Result<String> {
        if self.state.lock().stall {
            self.stalled.notify_one();
            while self.state.lock().stall {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        }
        let mut state = self.enter("upload")?;
        let uid = state.add(parent, name, false, std::fs::read(from)?)?;
        state.uploads += 1;
        Ok(uid)
    }

    async fn revise(&self, file: &str, from: &Path) -> Result<()> {
        let mut state = self.enter("revise")?;
        let body = std::fs::read(from)?;
        let node = state.get(file)?;
        node.0.size = body.len() as u64;
        node.1 = body;
        Ok(())
    }

    async fn rename(&self, uid: &str, name: &str) -> Result<()> {
        self.enter("rename")?.get(uid)?.0.name = name.into();
        Ok(())
    }

    async fn move_to(&self, uids: &[String], folder: &str) -> Result<()> {
        let mut state = self.enter("move_to")?;
        for uid in uids {
            state.get(uid)?.0.parent = Some(folder.into());
        }
        Ok(())
    }

    async fn trash(&self, uids: &[String]) -> Result<()> {
        let mut state = self.enter("trash")?;
        for uid in uids {
            state.nodes.remove(uid);
            state.trash.push(uid.clone());
        }
        Ok(())
    }

    async fn scan(&self, root: &str, kind: Kind) -> Result<Vec<ScannedSeries>> {
        let state = self.enter("scan")?;
        let entries: Vec<_> = state
            .nodes
            .values()
            .map(|(entry, _)| entry.clone())
            .collect();
        Ok(read_series(root, kind, &entries))
    }

    async fn changed(&self, _root: &str) -> Result<bool> {
        drop(self.enter("changed")?);
        Ok(true)
    }
}
