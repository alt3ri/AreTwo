//! Copy, move and folder rename, also between buckets and connections.

use crate::r2::{delete_keys, encode_copy_source, endpoint_for, err, file_name, folder_name, part_size_for, read_chunk, MAX_KEYS, PART_SIZE, R2};
use aws_sdk_s3::primitives::ByteStream;
use aws_sdk_s3::types::{CompletedMultipartUpload, CompletedPart};
use aws_sdk_s3::Client;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use tauri::{AppHandle, Emitter};
use tokio::task::JoinSet;

const PARALLEL: usize = 6;
const PARALLEL_SERVER_SIDE: usize = 16;
const MAX_FAILURES: usize = 10;
// Files over 5 GB cannot be copied in one request.
const SERVER_COPY_LIMIT: i64 = 5 * 1024 * 1024 * 1024;

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PasteItem {
    pub key: String,
    pub folder: bool,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum OnConflict {
    Ask,
    Skip,
    Replace,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PasteRequest {
    pub job_id: String,
    pub from_profile: String,
    pub from_bucket: String,
    pub items: Vec<PasteItem>,
    pub to_profile: String,
    pub to_bucket: String,
    pub to_prefix: String,
    pub remove_source: bool,
    pub on_conflict: OnConflict,
    #[serde(default)]
    pub new_name: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PasteFailure {
    pub key: String,
    pub error: String,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PasteReport {
    pub needs_decision: bool,
    pub conflicts: usize,
    pub total: usize,
    pub copied: usize,
    pub already_there: usize,
    pub skipped: usize,
    pub removed: usize,
    pub canceled: bool,
    pub failed: Vec<PasteFailure>,
}

#[derive(Clone, Serialize)]
struct PasteProgress {
    id: String,
    done: usize,
    total: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Remote {
    pub key: String,
    pub size: i64,
    pub etag: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Copy,
    AlreadyThere,
    Conflict,
}

#[derive(Clone, Debug)]
pub struct Step {
    pub from: Remote,
    pub to: String,
    pub action: Action,
}

#[derive(Default)]
pub struct Destination {
    pub objects: HashMap<String, Remote>,
    pub folders: HashSet<String>,
}

/// Finds an unused name, like "photo (copy).png".
pub fn free_name(name: &str, folder: bool, taken: impl Fn(&str) -> bool) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 && !folder => name.split_at(dot),
        _ => (name, ""),
    };
    let first = format!("{stem} (copy){ext}");
    if !taken(&first) {
        return first;
    }
    (2..)
        .map(|n| format!("{stem} (copy {n}){ext}"))
        .find(|candidate| !taken(candidate))
        .unwrap_or(first)
}

fn name_of(item: &PasteItem, new_name: Option<&str>) -> String {
    match new_name.map(|name| name.trim_matches('/')) {
        Some(name) if !name.is_empty() => name.to_string(),
        _ if item.folder => folder_name(&item.key),
        _ => file_name(&item.key),
    }
}

/// Decides where each file goes and if something is already there.
pub fn plan(
    sources: &[(PasteItem, Vec<Remote>)],
    to_prefix: &str,
    new_name: Option<&str>,
    same_place: bool,
    remove_source: bool,
    destination: &Destination,
) -> Result<Vec<Step>, String> {
    let mut steps: Vec<Step> = Vec::new();
    let mut planned: HashSet<String> = HashSet::new();

    for (item, objects) in sources {
        let name = name_of(item, new_name);
        if name.is_empty() {
            return Err(format!("\"{}\" has no name to paste", item.key));
        }
        let tail = if item.folder { "/" } else { "" };
        let mut target = format!("{to_prefix}{name}{tail}");
        if item.folder && same_place && target != item.key && target.starts_with(&item.key) {
            return Err(format!("\"{}\" cannot be placed inside itself", folder_name(&item.key)));
        }

        let onto_itself = same_place && target == item.key;
        if onto_itself && remove_source {
            continue;
        }
        if onto_itself || planned.contains(&target) {
            let fresh = free_name(&name, item.folder, |candidate| {
                let candidate = format!("{to_prefix}{candidate}{tail}");
                planned.contains(&candidate)
                    || destination.objects.contains_key(&candidate)
                    || destination.folders.contains(&candidate)
            });
            target = format!("{to_prefix}{fresh}{tail}");
        }
        planned.insert(target.clone());

        for object in objects {
            let to = if item.folder {
                format!("{target}{}", object.key.strip_prefix(&item.key).unwrap_or(&object.key))
            } else {
                target.clone()
            };
            let action = match destination.objects.get(&to) {
                None => Action::Copy,
                Some(there)
                    if there.size == object.size
                        && !there.etag.is_empty()
                        && there.etag == object.etag =>
                {
                    Action::AlreadyThere
                }
                Some(_) => Action::Conflict,
            };
            steps.push(Step { from: object.clone(), to, action });
        }
    }
    Ok(steps)
}

/// Lists what is inside a folder.
async fn list(
    client: &Client,
    bucket: &str,
    prefix: &str,
    one_level: bool,
    out: &mut Destination,
) -> Result<(), String> {
    let mut token: Option<String> = None;
    loop {
        let mut request = client
            .list_objects_v2()
            .bucket(bucket)
            .prefix(prefix)
            .set_continuation_token(token)
            .max_keys(MAX_KEYS);
        if one_level {
            request = request.delimiter("/");
        }
        let page = request.send().await.map_err(err)?;
        for object in page.contents() {
            let Some(key) = object.key() else { continue };
            out.objects.insert(
                key.to_string(),
                Remote {
                    key: key.to_string(),
                    size: object.size().unwrap_or_default(),
                    etag: object.e_tag().unwrap_or_default().trim_matches('"').to_string(),
                },
            );
        }
        for folder in page.common_prefixes() {
            if let Some(prefix) = folder.prefix() {
                out.folders.insert(prefix.to_string());
            }
        }
        token = page.next_continuation_token().map(str::to_string);
        if token.is_none() {
            return Ok(());
        }
    }
}

/// Where files are copied from and to.
struct Route {
    from: Client,
    from_bucket: String,
    to: Client,
    to_bucket: String,
    same_account: bool,
    same_profile: bool,
    verify: bool,
}

impl Route {
    /// Copies one file. R2 does the copy when it can, otherwise it is streamed.
    async fn carry(&self, step: &Step) -> Result<(), String> {
        if self.same_account && step.from.size <= SERVER_COPY_LIMIT {
            let copied = self
                .to
                .copy_object()
                .bucket(&self.to_bucket)
                .key(&step.to)
                .copy_source(encode_copy_source(&self.from_bucket, &step.from.key))
                .send()
                .await;
            match copied {
                Ok(_) => {}
                Err(_) if !self.same_profile => self.stream(step).await?,
                Err(e) => return Err(err(e)),
            }
        } else {
            self.stream(step).await?;
        }
        if self.verify {
            let there = self
                .to
                .head_object()
                .bucket(&self.to_bucket)
                .key(&step.to)
                .send()
                .await
                .map_err(err)?;
            if there.content_length().unwrap_or_default() != step.from.size {
                return Err("the copy does not match the original, so the original was kept".into());
            }
        }
        Ok(())
    }

    /// Copies a file by downloading and uploading it.
    async fn stream(&self, step: &Step) -> Result<(), String> {
        let source = self
            .from
            .get_object()
            .bucket(&self.from_bucket)
            .key(&step.from.key)
            .send()
            .await
            .map_err(err)?;
        let size = source.content_length().unwrap_or_default().max(0) as u64;
        let content_type = source.content_type().map(str::to_string);
        let cache_control = source.cache_control().map(str::to_string);
        let metadata = source.metadata().cloned();
        let mut body = source.body.into_async_read();

        if size <= PART_SIZE {
            let mut buffer = vec![0u8; size as usize];
            let read = read_chunk(&mut body, &mut buffer).await?;
            if read as u64 != size {
                return Err("the connection dropped while copying".into());
            }
            self.to
                .put_object()
                .bucket(&self.to_bucket)
                .key(&step.to)
                .set_content_type(content_type)
                .set_cache_control(cache_control)
                .set_metadata(metadata)
                .body(ByteStream::from(buffer))
                .send()
                .await
                .map_err(err)?;
            return Ok(());
        }

        let created = self
            .to
            .create_multipart_upload()
            .bucket(&self.to_bucket)
            .key(&step.to)
            .set_content_type(content_type)
            .set_cache_control(cache_control)
            .set_metadata(metadata)
            .send()
            .await
            .map_err(err)?;
        let upload_id = created.upload_id().unwrap_or_default().to_string();
        let sent = self.send_parts(step, &upload_id, &mut body, size).await;
        if sent.is_err() {
            let _ = self
                .to
                .abort_multipart_upload()
                .bucket(&self.to_bucket)
                .key(&step.to)
                .upload_id(&upload_id)
                .send()
                .await;
        }
        sent
    }

    /// Sends a big file in parts.
    async fn send_parts(
        &self,
        step: &Step,
        upload_id: &str,
        body: &mut (impl tokio::io::AsyncRead + Unpin),
        size: u64,
    ) -> Result<(), String> {
        let mut buffer = vec![0u8; part_size_for(size) as usize];
        let mut parts = Vec::new();
        let mut sent = 0u64;
        loop {
            let read = read_chunk(body, &mut buffer).await?;
            if read == 0 {
                break;
            }
            let number = parts.len() as i32 + 1;
            let part = self
                .to
                .upload_part()
                .bucket(&self.to_bucket)
                .key(&step.to)
                .upload_id(upload_id)
                .part_number(number)
                .body(ByteStream::from(buffer[..read].to_vec()))
                .send()
                .await
                .map_err(err)?;
            parts.push(
                CompletedPart::builder()
                    .part_number(number)
                    .set_e_tag(part.e_tag().map(str::to_string))
                    .build(),
            );
            sent += read as u64;
        }
        if sent != size {
            return Err("the connection dropped while copying".into());
        }
        self.to
            .complete_multipart_upload()
            .bucket(&self.to_bucket)
            .key(&step.to)
            .upload_id(upload_id)
            .multipart_upload(CompletedMultipartUpload::builder().set_parts(Some(parts)).build())
            .send()
            .await
            .map_err(err)?;
        Ok(())
    }
}

impl R2 {
    /// Runs a copy or move. Originals are removed only after their copy worked.
    pub async fn paste(&self, app: Option<&AppHandle>, job: PasteRequest) -> Result<PasteReport, String> {
        let (from_profile, from) = if job.remove_source {
            self.write_conn(&job.from_profile)?
        } else {
            self.conn(&job.from_profile)?
        };
        let (to_profile, to) = self.write_conn(&job.to_profile)?;
        let same_account =
            endpoint_for(&from_profile).to_lowercase() == endpoint_for(&to_profile).to_lowercase();
        let same_place = same_account && job.from_bucket == job.to_bucket;

        let new_name = job.new_name.as_deref();

        let mut beside = Destination::default();
        let mut sources = Vec::new();
        for item in &job.items {
            let mut found = Destination::default();
            if item.folder {
                list(&from, &job.from_bucket, &item.key, false, &mut found).await?;
            } else {
                let head = from
                    .head_object()
                    .bucket(&job.from_bucket)
                    .key(&item.key)
                    .send()
                    .await
                    .map_err(|e| format!("{}: {}", item.key, err(e)))?;
                found.objects.insert(
                    item.key.clone(),
                    Remote {
                        key: item.key.clone(),
                        size: head.content_length().unwrap_or_default(),
                        etag: head.e_tag().unwrap_or_default().trim_matches('"').to_string(),
                    },
                );
            }
            let mut objects: Vec<Remote> = found.objects.into_values().collect();
            objects.sort_by(|a, b| a.key.cmp(&b.key));
            sources.push((item.clone(), objects));
        }
        list(&to, &job.to_bucket, &job.to_prefix, true, &mut beside).await?;
        for item in job.items.iter().filter(|i| i.folder) {
            let target = format!("{}{}/", job.to_prefix, name_of(item, new_name));
            let exists = new_name.is_some() || beside.folders.contains(&target);
            if exists && !(same_place && target == item.key) {
                list(&to, &job.to_bucket, &target, false, &mut beside).await?;
            }
        }

        let steps = plan(&sources, &job.to_prefix, new_name, same_place, job.remove_source, &beside)?;
        let mut report = PasteReport {
            total: steps.len(),
            conflicts: steps.iter().filter(|s| s.action == Action::Conflict).count(),
            ..Default::default()
        };
        // Ask first if files would be overwritten.
        if report.conflicts > 0 && job.on_conflict == OnConflict::Ask {
            report.needs_decision = true;
            return Ok(report);
        }

        self.clear_cancel(&job.job_id);
        let route = std::sync::Arc::new(Route {
            from: from.clone(),
            from_bucket: job.from_bucket.clone(),
            to,
            to_bucket: job.to_bucket.clone(),
            same_account,
            same_profile: job.from_profile == job.to_profile,
            verify: job.remove_source,
        });

        // Copy several files at once.
        let mut finished: Vec<String> = Vec::new();
        let mut running: JoinSet<(String, Result<(), String>)> = JoinSet::new();
        let mut queue = steps.into_iter();
        let mut done = 0usize;
        let parallel = if same_account { PARALLEL_SERVER_SIDE } else { PARALLEL };
        loop {
            while running.len() < parallel {
                if self.is_canceled(&job.job_id) {
                    report.canceled = true;
                    break;
                }
                if report.failed.len() >= MAX_FAILURES {
                    break;
                }
                let Some(step) = queue.next() else { break };
                match step.action {
                    Action::AlreadyThere => {
                        report.already_there += 1;
                        done += 1;
                        finished.push(step.from.key);
                    }
                    Action::Conflict if job.on_conflict != OnConflict::Replace => {
                        report.skipped += 1;
                        done += 1;
                    }
                    _ => {
                        let route = route.clone();
                        running.spawn(async move {
                            let outcome = route.carry(&step).await;
                            (step.from.key, outcome)
                        });
                    }
                }
            }
            let Some(result) = running.join_next().await else { break };
            let (key, outcome) = result.map_err(err)?;
            done += 1;
            match outcome {
                Ok(()) => {
                    report.copied += 1;
                    finished.push(key);
                }
                Err(error) => report.failed.push(PasteFailure { key, error }),
            }
            if let Some(app) = app {
                let _ = app.emit(
                    "paste://progress",
                    PasteProgress { id: job.job_id.clone(), done, total: report.total },
                );
            }
        }
        self.clear_cancel(&job.job_id);

        // Moving: remove the originals that were copied.
        if job.remove_source && !finished.is_empty() {
            delete_keys(&from, &job.from_bucket, &finished).await.map_err(|e| {
                format!("everything was copied, but some originals could not be removed: {e}")
            })?;
            report.removed = finished.len();
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(key: &str, etag: &str) -> Remote {
        Remote { key: key.into(), size: 1, etag: etag.into() }
    }

    fn file(key: &str) -> (PasteItem, Vec<Remote>) {
        (PasteItem { key: key.into(), folder: false }, vec![remote(key, "e")])
    }

    fn folder(prefix: &str, keys: &[&str]) -> (PasteItem, Vec<Remote>) {
        (
            PasteItem { key: prefix.into(), folder: true },
            keys.iter().map(|k| remote(k, "e")).collect(),
        )
    }

    fn there(objects: &[(&str, &str)], folders: &[&str]) -> Destination {
        Destination {
            objects: objects.iter().map(|(k, e)| (k.to_string(), remote(k, e))).collect(),
            folders: folders.iter().map(|f| f.to_string()).collect(),
        }
    }

    fn targets(steps: &[Step]) -> Vec<&str> {
        steps.iter().map(|s| s.to.as_str()).collect()
    }

    #[test]
    fn files_and_folders_land_under_the_target() {
        let sources = [file("a/x.png"), folder("a/sub/", &["a/sub/", "a/sub/deep/y.png"])];
        let steps = plan(&sources, "b/", None, true, true, &there(&[], &[])).unwrap();
        assert_eq!(targets(&steps), ["b/x.png", "b/sub/", "b/sub/deep/y.png"]);
    }

    #[test]
    fn a_folder_never_goes_into_itself() {
        let sources = [folder("a/", &["a/x.png"])];
        assert!(plan(&sources, "a/", None, true, true, &there(&[], &[])).is_err());
        assert!(plan(&sources, "a/b/", None, true, false, &there(&[], &[])).is_err());
        assert!(plan(&sources, "a/b/", None, false, true, &there(&[], &[])).is_ok());
        assert!(plan(&sources, "ab/", None, true, true, &there(&[], &[])).is_ok());
    }

    #[test]
    fn renaming_a_folder_merges_into_one_that_already_exists() {
        let here = there(&[("a/photos/x.png", "e")], &["a/Photos/", "a/photos/"]);
        let sources = [folder("a/Photos/", &["a/Photos/x.png", "a/Photos/Summer/y.png"])];
        let steps = plan(&sources, "a/", Some("photos"), true, true, &here).unwrap();
        assert_eq!(targets(&steps), ["a/photos/x.png", "a/photos/Summer/y.png"]);
        assert_eq!(steps[0].action, Action::AlreadyThere);
        assert_eq!(steps[1].action, Action::Copy);
        assert!(plan(&sources, "a/", Some("Photos/Old"), true, true, &here).is_err());
        assert!(plan(&sources, "a/", Some("Photos"), true, true, &here).unwrap().is_empty());
    }

    #[test]
    fn moving_something_to_where_it_already_is_does_nothing() {
        let here = there(&[("a/x.png", "e")], &["a/sub/"]);
        let sources = [file("a/x.png"), folder("a/sub/", &["a/sub/y.png"])];
        assert!(plan(&sources, "a/", None, true, true, &here).unwrap().is_empty());
    }

    #[test]
    fn pasting_a_copy_next_to_the_original_picks_a_free_name() {
        let here = there(&[("a/x.png", "e"), ("a/x (copy).png", "e")], &["a/sub/"]);
        let sources = [file("a/x.png"), folder("a/sub/", &["a/sub/y.png"])];
        let steps = plan(&sources, "a/", None, true, false, &here).unwrap();
        assert_eq!(targets(&steps), ["a/x (copy 2).png", "a/sub (copy)/y.png"]);
    }

    #[test]
    fn same_named_files_from_different_folders_do_not_overwrite_each_other() {
        let sources = [file("a/x.png"), file("b/x.png")];
        let steps = plan(&sources, "c/", None, true, true, &there(&[], &[])).unwrap();
        assert_eq!(targets(&steps), ["c/x.png", "c/x (copy).png"]);
    }

    #[test]
    fn existing_objects_are_either_identical_or_a_conflict() {
        let here = there(&[("b/x.png", "e"), ("b/y.png", "other")], &[]);
        let steps = plan(&[file("a/x.png"), file("a/y.png"), file("a/z.png")], "b/", None, true, true, &here).unwrap();
        let actions: Vec<_> = steps.iter().map(|s| s.action.clone()).collect();
        assert_eq!(actions, [Action::AlreadyThere, Action::Conflict, Action::Copy]);
    }
}
