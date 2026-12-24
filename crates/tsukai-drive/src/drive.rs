//! [`Drive`] over the Proton SDK.

use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use proton_drive_rs::{DriveEventScopeId, ModificationTime, Node, NodeKind, ProtonDriveClient};
use proton_drive_tree_rs::{TreeSource, WalkOptions, changes, walk};
use proton_sdk::error::ProtonError;
use proton_sdk::ids::{LinkId, NodeUid, VolumeId};
use tsukai_core::release::Kind;
use tsukai_core::store::ScannedSeries;

use crate::account::Account;
use crate::{Drive, Entry, Quota, SignedOut, Volume, media_type, read_series};

pub(crate) type Seen = (changes::TreeIndex, proton_sdk::ids::DriveEventId);

fn parse(uid: &str) -> Result<NodeUid> {
    let (volume, link) = uid
        .split_once('~')
        .filter(|(volume, link)| !volume.is_empty() && !link.is_empty())
        .with_context(|| format!("{uid:?} is not a Drive id"))?;
    Ok(NodeUid::new(VolumeId::from(volume), LinkId::from(link)))
}

fn parse_all(uids: &[String]) -> Result<Vec<NodeUid>> {
    uids.iter().map(|uid| parse(uid)).collect()
}

/// In the trash, or an upload that never finished.
fn is_absent(node: &Node) -> bool {
    node.trashed
        || matches!(
            &node.kind,
            NodeKind::File {
                active_revision_id: None,
                ..
            }
        )
}

fn entry(node: Node) -> Entry {
    let size = match &node.kind {
        NodeKind::Folder => 0,
        NodeKind::File {
            claimed_size,
            total_size_on_storage,
            ..
        } => claimed_size.unwrap_or(*total_size_on_storage).max(0) as u64,
    };
    Entry {
        uid: node.uid.to_string(),
        parent: node.parent_uid.as_ref().map(ToString::to_string),
        folder: node.is_folder(),
        name: node.name,
        size,
    }
}

/// Walks without the plaintext sizes, which cost a key derivation a file.
struct Light(ProtonDriveClient);

#[async_trait]
impl TreeSource for Light {
    type Node = Node;
    type Error = ProtonError;

    async fn children(&self, folder: &NodeUid) -> Result<Vec<Node>, ProtonError> {
        let uids = self.0.enumerate_folder_children_node_uids(folder).await?;
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let mut nodes = self.0.enumerate_nodes_light(&uids).await?;
        nodes.retain(|node| !is_absent(node));
        Ok(nodes)
    }

    fn is_retriable(error: &ProtonError) -> bool {
        error.is_retriable()
    }
}

impl Account {
    /// Tell a session that is over from every other failure.
    pub(crate) fn judge<T>(&self, result: Result<T, ProtonError>) -> Result<T> {
        result.map_err(|error| {
            let over = matches!(&error, ProtonError::Api(e)
                if e.is_unauthorized() || e.is_invalid_refresh_token() || e.is_insufficient_scope());
            if over || matches!(error, ProtonError::KeysLocked) {
                self.dropped();
                anyhow!(SignedOut)
            } else {
                error.into()
            }
        })
    }

    fn each(&self, results: Vec<(NodeUid, Result<(), ProtonError>)>) -> Result<()> {
        for (_, result) in results {
            self.judge(result)?;
        }
        Ok(())
    }

    async fn blocking<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T, ProtonError>> + Send + 'static,
    ) -> Result<T> {
        self.judge(on_a_thread(work).await?)
    }

    /// That Drive now holds a file of `size`, going by Drive.
    async fn confirm(&self, client: &ProtonDriveClient, uid: &NodeUid, size: u64) -> Result<()> {
        let node = self.judge(client.enumerate_nodes(std::slice::from_ref(uid)).await)?;
        match node.into_iter().next() {
            Some(node) if !is_absent(&node) && entry(node.clone()).size == size => Ok(()),
            _ => bail!("the upload did not arrive whole"),
        }
    }
}

/// The SDK reads the file with blocking calls, so uploads get a thread. Whoever
/// stops waiting stops the upload too, which leaves a draft behind as a crash
/// would.
async fn on_a_thread<T: Send + 'static>(
    work: impl Future<Output = T> + Send + 'static,
) -> Result<T> {
    let runtime = tokio::runtime::Handle::current();
    let (waiting, given_up) = tokio::sync::oneshot::channel::<()>();
    let work = async {
        tokio::select! {
            done = work => Some(done),
            _ = given_up => None,
        }
    };
    let done = tokio::task::spawn_blocking(move || runtime.block_on(work)).await?;
    drop(waiting);
    done.context("the upload was given up")
}

/// A file that notes how far it has been read.
struct Counted {
    file: std::fs::File,
    sent: Arc<AtomicU64>,
}

impl Read for Counted {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.file.read(buffer)?;
        self.sent.fetch_add(read as u64, Ordering::Relaxed);
        Ok(read)
    }
}

struct Upload {
    file: Counted,
    size: u64,
    modified: Option<ModificationTime>,
}

fn open(path: &Path, sent: &Arc<AtomicU64>) -> Result<Upload> {
    let file =
        std::fs::File::open(path).with_context(|| format!("could not open {}", path.display()))?;
    let about = file.metadata()?;
    if !about.is_file() || about.len() == 0 {
        bail!("{} is empty or not a file", path.display());
    }
    sent.store(0, Ordering::Relaxed);
    Ok(Upload {
        size: about.len(),
        modified: about
            .modified()
            .ok()
            .map(|at| chrono::DateTime::<chrono::Utc>::from(at).fixed_offset()),
        file: Counted {
            file,
            sent: sent.clone(),
        },
    })
}

#[async_trait]
impl Drive for Account {
    async fn volumes(&self) -> Result<Vec<Volume>> {
        let client = self.drive(false).await?;
        let my_files = self.judge(client.get_my_files_folder().await)?;
        let mut volumes = vec![Volume {
            uid: my_files.uid.to_string(),
            name: "My Files".into(),
            device: false,
        }];
        for device in self.judge(client.enumerate_devices().await)? {
            volumes.push(Volume {
                uid: device.root_folder_uid.to_string(),
                name: device.name.unwrap_or_else(|_| "Unnamed computer".into()),
                device: true,
            });
        }
        Ok(volumes)
    }

    async fn quota(&self) -> Result<Quota> {
        let client = self.drive(false).await?;
        let quota = self.judge(client.account().quota().await)?;
        Ok(Quota {
            used: quota.used_space.max(0) as u64,
            total: quota.max_space.max(0) as u64,
        })
    }

    async fn entry(&self, uid: &str) -> Result<Option<Entry>> {
        let client = self.drive(false).await?;
        let node = self.judge(client.get_node(&parse(uid)?).await)?;
        Ok(node.filter(|node| !is_absent(node)).map(entry))
    }

    async fn children(&self, folder: &str) -> Result<Vec<Entry>> {
        let client = self.drive(false).await?;
        let uids = self.judge(
            client
                .enumerate_folder_children_node_uids(&parse(folder)?)
                .await,
        )?;
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let nodes = self.judge(client.enumerate_nodes_light(&uids).await)?;
        Ok(nodes
            .into_iter()
            .filter(|node| !is_absent(node))
            .map(entry)
            .collect())
    }

    async fn create_folder(&self, parent: &str, name: &str) -> Result<String> {
        let client = self.drive(false).await?;
        let uid = self.judge(client.create_folder(&parse(parent)?, name, None).await)?;
        Ok(uid.to_string())
    }

    async fn read(&self, uid: &str, offset: u64, length: u64) -> Result<Vec<u8>> {
        let client = self.drive(false).await?;
        self.judge(client.download_range(&parse(uid)?, offset, length).await)
    }

    async fn upload(&self, parent: &str, name: &str, from: &Path) -> Result<String> {
        let client = self.drive(false).await?;
        let parent = parse(parent)?;
        let upload = open(from, &self.sent)?;
        let size = upload.size;
        let (own, name) = (client.clone(), name.to_owned());
        let sealed = self
            .blocking(async move {
                own.upload_file_replacing_draft_sealed(
                    &parent,
                    &name,
                    media_type(&name),
                    upload.file,
                    upload.size as i64,
                    Vec::new(),
                    upload.modified,
                    false,
                )
                .await
            })
            .await?;
        self.confirm(&client, &sealed.node_uid, size).await?;
        Ok(sealed.node_uid.to_string())
    }

    async fn revise(&self, file: &str, from: &Path) -> Result<()> {
        let client = self.drive(false).await?;
        let uid = parse(file)?;
        let upload = open(from, &self.sent)?;
        let size = upload.size;
        let (own, target) = (client.clone(), uid.clone());
        self.blocking(async move {
            own.upload_new_revision_sealed(
                &target,
                upload.file,
                upload.size as i64,
                Vec::new(),
                upload.modified,
            )
            .await
        })
        .await?;
        self.confirm(&client, &uid, size).await
    }

    fn sent(&self) -> u64 {
        self.sent.load(Ordering::Relaxed)
    }

    async fn rename(&self, uid: &str, name: &str) -> Result<()> {
        let client = self.drive(false).await?;
        let uid = parse(uid)?;
        let node = self
            .judge(client.get_node(&uid).await)?
            .context("it is no longer in your Drive")?;
        let media_type = node.is_file().then(|| media_type(name));
        self.judge(client.rename_node(&uid, name, media_type).await)
    }

    async fn move_to(&self, uids: &[String], folder: &str) -> Result<()> {
        let client = self.drive(false).await?;
        let results = client.move_nodes(&parse_all(uids)?, &parse(folder)?).await;
        self.each(self.judge(results)?)
    }

    async fn trash(&self, uids: &[String]) -> Result<()> {
        let client = self.drive(false).await?;
        let results = client.trash_nodes(&parse_all(uids)?).await;
        self.each(self.judge(results)?)
    }

    async fn scan(&self, root: &str, kind: Kind) -> Result<Vec<ScannedSeries>> {
        let client = self.drive(true).await?;
        let uid = parse(root)?;
        let scope = DriveEventScopeId::new(uid.volume_id.clone());
        // Before the walk, so a change made during it is seen next time.
        let poll = self.judge(changes::poll(&client, &scope, None).await)?;
        let node = self
            .judge(client.get_node(&uid).await)?
            .filter(|node| !node.trashed)
            .context("the library folder is no longer in your Drive")?;
        let nodes = match walk(&Light(client), node, &WalkOptions::default(), |_| {}).await {
            Ok(nodes) => nodes,
            Err(proton_drive_tree_rs::WalkError::Source(e)) => return self.judge(Err(e)),
            Err(e) => return Err(e.into()),
        };
        let index = changes::TreeIndex::from_nodes(&nodes);
        let entries: Vec<Entry> = nodes.into_iter().map(entry).collect();
        let series = read_series(root, kind, &entries);
        self.seen
            .lock()
            .insert(root.to_owned(), (index, poll.cursor));
        Ok(series)
    }

    async fn changed(&self, root: &str) -> Result<bool> {
        let client = self.drive(false).await?;
        let Some(cursor) = self.seen.lock().get(root).map(|seen| seen.1.clone()) else {
            return Ok(true);
        };
        let scope = DriveEventScopeId::new(parse(root)?.volume_id);
        let poll = self.judge(changes::poll(&client, &scope, Some(&cursor)).await)?;
        let mut seen = self.seen.lock();
        let Some(seen) = seen.get_mut(root) else {
            return Ok(true);
        };
        if seen.0.is_affected_by(&poll) {
            // The cursor stays, so this answer repeats until a scan succeeds.
            return Ok(true);
        }
        seen.1 = poll.cursor;
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_upload_nobody_waits_for_ends() {
        assert_eq!(on_a_thread(async { 7 }).await.unwrap(), 7);

        let (held, mut ended) = tokio::sync::mpsc::channel::<()>(1);
        let (begun, began) = tokio::sync::oneshot::channel();
        let upload = tokio::spawn(on_a_thread(async move {
            let _held = held;
            begun.send(()).unwrap();
            std::future::pending::<()>().await;
        }));
        began.await.unwrap();
        upload.abort();
        let patience = std::time::Duration::from_secs(10);
        let end = tokio::time::timeout(patience, ended.recv()).await;
        assert_eq!(end.unwrap(), None);
    }

    #[test]
    fn ids_are_read_back_as_they_are_written() {
        let uid = parse("volume==~link==").unwrap();
        assert_eq!(uid.to_string(), "volume==~link==");
        for bad in ["", "~", "volume", "volume~", "~link"] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }
}

/// Against a real account, in a folder of its own that ends up in the trash:
///
/// ```sh
/// TSUKAI_LIVE_SESSION=data/proton-session TSUKAI_LIVE_KEY=session.key \
///     cargo test -p tsukai-drive live -- --ignored
/// ```
#[cfg(test)]
mod live {
    use super::*;
    use crate::SessionStore;

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs a Proton session"]
    async fn a_file_is_uploaded_revised_moved_and_put_in_the_trash() {
        let path = |name| std::path::PathBuf::from(std::env::var(name).unwrap());
        let key = path("TSUKAI_LIVE_KEY");
        let store = SessionStore::open(path("TSUKAI_LIVE_SESSION"), &key, false).unwrap();
        let account = Account::open(store).unwrap();
        let home = account.volumes().await.unwrap().remove(0).uid;
        let name = format!("tsukai-test-{}", std::process::id());
        let root = account.create_folder(&home, &name).await.unwrap();

        // Whatever happens in there, the folder does not stay behind.
        let result = tokio::spawn({
            let root = root.clone();
            let account = std::sync::Arc::new(account);
            let own = account.clone();
            async move { (exercise(&own, &root).await, account) }
        })
        .await
        .unwrap();
        let (result, account) = result;
        account.trash(&[root]).await.unwrap();
        result.unwrap();
    }

    async fn exercise(account: &Account, root: &str) -> Result<()> {
        let dir = tempfile::tempdir()?;
        let local = dir.path().join("video");
        // Over one block, so the ordinary upload path is the one tried.
        std::fs::write(&local, vec![7u8; 5_000_000])?;
        let series = account.create_folder(root, "Harbor").await?;
        let season = account.create_folder(&series, "Season 01").await?;
        let name = "[Oak] Harbor - S01E01.mkv";
        let file = account.upload(&series, name, &local).await?;
        assert_eq!(account.scan(root, Kind::Anime).await?[0].files.len(), 1);
        assert!(!account.changed(root).await?);

        std::fs::write(&local, vec![8u8; 4_500_000])?;
        account.revise(&file, &local).await?;
        account.rename(&file, "[Oak] Harbor - S01E01v2.mkv").await?;
        account
            .move_to(std::slice::from_ref(&file), &season)
            .await?;
        let inside = account.children(&season).await?;
        assert_eq!(inside.len(), 1);
        assert_eq!((&inside[0].uid, inside[0].size), (&file, 4_500_000));
        assert_eq!(inside[0].name, "[Oak] Harbor - S01E01v2.mkv");

        account.trash(std::slice::from_ref(&file)).await?;
        assert!(account.children(&season).await?.is_empty());
        assert!(account.entry(&file).await?.is_none());
        Ok(())
    }
}
