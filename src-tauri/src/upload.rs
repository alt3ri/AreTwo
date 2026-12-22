//! Uploads files with live progress. Big files go in parts and can resume.

use crate::etag;
use crate::images;
use crate::r2::{err, part_size_for, read_chunk, PART_SIZE, R2};
use aws_sdk_s3::config::interceptors::BeforeTransmitInterceptorContextMut;
use aws_sdk_s3::config::{ConfigBag, Intercept, RuntimeComponents};
use aws_sdk_s3::error::BoxError;
use aws_sdk_s3::primitives::{ByteStream, SdkBody};
use aws_sdk_s3::types::{CompletedMultipartUpload, CompletedPart};
use aws_sdk_s3::Client;
use bytes::Bytes;
use futures_util::{stream, StreamExt, TryStreamExt};
use http_body::{Body, Frame, SizeHint};
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{ready, Context, Poll};
use std::time::Duration;
use tauri::AppHandle;
use tokio::io::AsyncSeekExt;

pub const CONNECTIONS: usize = 8;
const PARTS_AT_ONCE: usize = 6;
const SLICE: usize = 64 * 1024;
// The last bytes sent may not have arrived yet, so they are not counted.
const UNCONFIRMED: u64 = 1024 * 1024;
const TICK: Duration = Duration::from_millis(200);
const CANCELED: &str = "upload canceled";

/// Total bytes sent for one file.
pub struct Meter {
    total: u64,
    moved: AtomicU64,
}

impl Meter {
    pub fn new(total: u64) -> Arc<Self> {
        Arc::new(Self { total, moved: AtomicU64::new(0) })
    }

    fn add(&self, bytes: u64) {
        self.moved.fetch_add(bytes, Ordering::Relaxed);
    }

    fn take_back(&self, bytes: u64) {
        self.moved.fetch_sub(bytes, Ordering::Relaxed);
    }

    fn moved(&self) -> u64 {
        self.moved.load(Ordering::Relaxed).min(self.total)
    }
}

/// Counts the bytes of one request.
#[derive(Clone)]
struct Tally {
    meter: Arc<Meter>,
    sent: Arc<AtomicU64>,
}

impl Tally {
    fn new(meter: &Arc<Meter>) -> Self {
        Self { meter: meter.clone(), sent: Arc::default() }
    }

    fn add(&self, bytes: u64) {
        let before = self.sent.fetch_add(bytes, Ordering::Relaxed);
        let after = before + bytes;
        self.meter.add(after.saturating_sub(UNCONFIRMED) - before.saturating_sub(UNCONFIRMED));
    }

    fn restart(&self) {
        let sent = self.sent.swap(0, Ordering::Relaxed);
        self.meter.take_back(sent.saturating_sub(UNCONFIRMED));
    }

    fn confirm(&self) {
        self.meter.add(self.sent.load(Ordering::Relaxed).min(UNCONFIRMED));
    }
}

impl std::fmt::Debug for Tally {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tally")
    }
}

impl Intercept for Tally {
    fn name(&self) -> &'static str {
        "Tally"
    }

    fn modify_before_transmit(
        &self,
        context: &mut BeforeTransmitInterceptorContextMut<'_>,
        _components: &RuntimeComponents,
        _config: &mut ConfigBag,
    ) -> Result<(), BoxError> {
        self.restart();
        let tally = self.clone();
        let body = std::mem::replace(context.request_mut().body_mut(), SdkBody::taken());
        *context.request_mut().body_mut() = body.map_preserve_contents(move |inner| {
            SdkBody::from_body_1_x(Counted { inner, held: Bytes::new(), tally: tally.clone() })
        });
        Ok(())
    }
}

/// Request body that counts bytes as they are sent.
struct Counted {
    inner: SdkBody,
    held: Bytes,
    tally: Tally,
}

impl Body for Counted {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        while self.held.is_empty() {
            match ready!(Pin::new(&mut self.inner).poll_frame(cx)) {
                Some(Ok(frame)) => match frame.into_data() {
                    Ok(data) => self.held = data,
                    Err(trailers) => return Poll::Ready(Some(Ok(trailers))),
                },
                Some(Err(e)) => return Poll::Ready(Some(Err(e))),
                None => return Poll::Ready(None),
            }
        }
        let size = self.held.len().min(SLICE);
        let slice = self.held.split_to(size);
        self.tally.add(size as u64);
        Poll::Ready(Some(Ok(Frame::data(slice))))
    }

    fn is_end_stream(&self) -> bool {
        self.held.is_empty() && self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        let inner = Body::size_hint(&self.inner);
        let held = self.held.len() as u64;
        let mut hint = SizeHint::new();
        if let Some(upper) = inner.upper() {
            hint.set_upper(upper + held);
        }
        hint.set_lower(inner.lower() + held);
        hint
    }
}

/// One file to upload.
pub struct Job<'a> {
    pub client: &'a Client,
    pub bucket: &'a str,
    pub key: &'a str,
    pub path: &'a str,
    pub total: u64,
    pub app: Option<&'a AppHandle>,
    pub transfer_id: &'a str,
}

struct Session {
    id: String,
    have: HashMap<i32, (String, u64)>,
}

/// Old parts can be reused only if their sizes match.
fn usable(have: &HashMap<i32, (String, u64)>, part_size: u64, total: u64) -> bool {
    have.iter().all(|(number, (_, size))| {
        let start = (*number as u64).saturating_sub(1) * part_size;
        start < total && *size == part_size.min(total - start)
    })
}

impl Job<'_> {
    fn unreadable(&self, e: impl std::fmt::Display) -> String {
        format!("cannot read {}: {e}", self.path)
    }

    async fn parts_of(&self, upload_id: &str) -> Result<HashMap<i32, (String, u64)>, String> {
        let mut have = HashMap::new();
        let mut parts = self
            .client
            .list_parts()
            .bucket(self.bucket)
            .key(self.key)
            .upload_id(upload_id)
            .into_paginator()
            .items()
            .send();
        while let Some(part) = parts.next().await {
            let part = part.map_err(err)?;
            have.insert(
                part.part_number().unwrap_or_default(),
                (
                    part.e_tag().unwrap_or_default().to_string(),
                    part.size().unwrap_or_default().max(0) as u64,
                ),
            );
        }
        Ok(have)
    }

    /// Finds an interrupted upload of this file to continue.
    async fn unfinished(&self, r2: &R2) -> Option<Session> {
        let listed = self
            .client
            .list_multipart_uploads()
            .bucket(self.bucket)
            .prefix(self.key)
            .send()
            .await
            .ok()?;
        let mut found: Vec<_> = listed
            .uploads()
            .iter()
            .filter(|u| u.key() == Some(self.key))
            .filter_map(|u| Some((u.initiated().map(|t| t.secs()), u.upload_id()?.to_string())))
            .collect();
        found.sort();
        while let Some((_, id)) = found.pop() {
            if !r2.claim(&id) {
                continue;
            }
            match self.parts_of(&id).await {
                Ok(have) if !have.is_empty() && usable(&have, part_size_for(self.total), self.total) => {
                    return Some(Session { id, have });
                }
                _ => r2.release(&id),
            }
        }
        None
    }

    /// Continues an old upload or starts a new one.
    async fn open(&self, r2: &R2) -> Result<Session, String> {
        if let Some(session) = self.unfinished(r2).await {
            return Ok(session);
        }
        let created = self
            .client
            .create_multipart_upload()
            .bucket(self.bucket)
            .key(self.key)
            .content_type(images::content_type(self.key))
            .send()
            .await
            .map_err(err)?;
        let id = created.upload_id().unwrap_or_default().to_string();
        r2.claim(&id);
        Ok(Session { id, have: HashMap::new() })
    }

    /// Uploads a small file in one request.
    async fn put(&self, r2: &R2, meter: &Arc<Meter>) -> Result<(), String> {
        let _slot = r2.upload_slots.acquire().await.map_err(err)?;
        let body = ByteStream::read_from()
            .path(self.path)
            .buffer_size(SLICE)
            .build()
            .await
            .map_err(|e| self.unreadable(e))?;
        self.client
            .put_object()
            .bucket(self.bucket)
            .key(self.key)
            .content_type(images::content_type(self.key))
            .body(body)
            .customize()
            .interceptor(Tally::new(meter))
            .send()
            .await
            .map_err(err)?;
        Ok(())
    }

    /// Uploads one part, or skips it if R2 already has it.
    async fn part(
        &self,
        r2: &R2,
        meter: &Arc<Meter>,
        session: &Session,
        number: i32,
    ) -> Result<CompletedPart, String> {
        let _slot = r2.upload_slots.acquire().await.map_err(err)?;
        let part_size = part_size_for(self.total);
        let start = (number as u64 - 1) * part_size;
        let size = part_size.min(self.total - start);
        let mut file = tokio::fs::File::open(self.path).await.map_err(|e| self.unreadable(e))?;
        file.seek(std::io::SeekFrom::Start(start)).await.map_err(|e| self.unreadable(e))?;
        let mut chunk = vec![0u8; size as usize];
        let read = read_chunk(&mut file, &mut chunk).await.map_err(|e| self.unreadable(e))?;
        if read as u64 != size {
            return Err(self.unreadable("the file changed while it was uploading"));
        }
        let done = CompletedPart::builder().part_number(number);
        if let Some((tag, _)) = session.have.get(&number) {
            if tag.trim_matches('"').eq_ignore_ascii_case(&etag::md5_hex(&chunk)) {
                meter.add(size);
                return Ok(done.e_tag(tag).build());
            }
        }
        let tally = Tally::new(meter);
        let sent = self
            .client
            .upload_part()
            .bucket(self.bucket)
            .key(self.key)
            .upload_id(&session.id)
            .part_number(number)
            .body(ByteStream::from(chunk))
            .customize()
            .interceptor(tally.clone())
            .send()
            .await
            .map_err(err)?;
        tally.confirm();
        Ok(done.set_e_tag(sent.e_tag().map(str::to_string)).build())
    }

    /// Uploads all parts, then joins them.
    async fn parts(&self, r2: &R2, meter: &Arc<Meter>, session: &Session) -> Result<(), String> {
        let count = self.total.div_ceil(part_size_for(self.total)) as i32;
        let jobs: Vec<_> = (1..=count).map(|number| self.part(r2, meter, session, number)).collect();
        let mut parts: Vec<CompletedPart> =
            stream::iter(jobs).buffer_unordered(PARTS_AT_ONCE).try_collect().await?;
        parts.sort_by_key(|part| part.part_number());
        self.client
            .complete_multipart_upload()
            .bucket(self.bucket)
            .key(self.key)
            .upload_id(&session.id)
            .multipart_upload(CompletedMultipartUpload::builder().set_parts(Some(parts)).build())
            .send()
            .await
            .map_err(err)?;
        Ok(())
    }

    /// Removes the parts of a canceled upload.
    async fn abort(&self, upload_id: &str) {
        let _ = self
            .client
            .abort_multipart_upload()
            .bucket(self.bucket)
            .key(self.key)
            .upload_id(upload_id)
            .send()
            .await;
    }

    /// Reports progress and stops if the user cancels.
    async fn watched(
        &self,
        r2: &R2,
        meter: &Meter,
        work: impl std::future::Future<Output = Result<(), String>>,
    ) -> Result<(), String> {
        let canceled = async {
            let mut shown = 0;
            while !r2.is_canceled(self.transfer_id) {
                let moved = meter.moved();
                if moved != shown {
                    shown = moved;
                    r2.emit(self.app, self.transfer_id, moved as i64, self.total as i64);
                }
                tokio::time::sleep(TICK).await;
            }
        };
        tokio::select! {
            done = work => done,
            _ = canceled => {
                r2.clear_cancel(self.transfer_id);
                Err(CANCELED.into())
            }
        }
    }

    pub async fn run(&self, r2: &R2) -> Result<(), String> {
        let meter = Meter::new(self.total);
        if self.total <= PART_SIZE {
            return self.watched(r2, &meter, self.put(r2, &meter)).await;
        }
        let session = self.open(r2).await?;
        let sent = self.watched(r2, &meter, self.parts(r2, &meter, &session)).await;
        if sent.as_ref().is_err_and(|e| e == CANCELED || e.starts_with("cannot read")) {
            self.abort(&session.id).await;
        }
        r2.release(&session.id);
        sent
    }
}

impl R2 {
    /// Stops two transfers from using the same upload.
    fn claim(&self, upload_id: &str) -> bool {
        self.open_uploads.lock().unwrap().insert(upload_id.to_string())
    }

    fn release(&self, upload_id: &str) {
        self.open_uploads.lock().unwrap().remove(upload_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn have(parts: &[(i32, u64)]) -> HashMap<i32, (String, u64)> {
        parts.iter().map(|(n, size)| (*n, (String::new(), *size))).collect()
    }

    #[test]
    fn only_matching_part_sizes_are_resumed() {
        assert!(usable(&have(&[(1, 8), (3, 4)]), 8, 20));
        assert!(!usable(&have(&[(1, 5), (2, 5)]), 8, 20));
        assert!(!usable(&have(&[(3, 8)]), 8, 20));
        assert!(!usable(&have(&[(4, 8)]), 8, 20));
    }

    #[test]
    fn a_restarted_part_is_not_counted_twice() {
        let meter = Meter::new(10 * UNCONFIRMED);
        let tally = Tally::new(&meter);
        tally.add(3 * UNCONFIRMED);
        tally.restart();
        assert_eq!(meter.moved(), 0);
        tally.add(UNCONFIRMED / 2);
        assert_eq!(meter.moved(), 0);
        tally.add(UNCONFIRMED);
        assert_eq!(meter.moved(), UNCONFIRMED / 2);
        tally.confirm();
        assert_eq!(meter.moved(), UNCONFIRMED + UNCONFIRMED / 2);
    }

    #[tokio::test]
    async fn a_counted_body_keeps_its_bytes_and_length() {
        let data: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        let meter = Meter::new(data.len() as u64);
        let tally = Tally::new(&meter);
        let mut body = Counted {
            inner: SdkBody::from(data.clone()),
            held: Bytes::new(),
            tally: tally.clone(),
        };
        assert_eq!(Body::size_hint(&body).exact(), Some(200_000));
        let mut seen = Vec::new();
        while let Some(frame) =
            std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await
        {
            seen.extend_from_slice(&frame.unwrap().into_data().unwrap());
            assert_eq!(Body::size_hint(&body).exact(), Some((200_000 - seen.len()) as u64));
        }
        assert_eq!(seen, data);
        tally.confirm();
        assert_eq!(meter.moved(), 200_000);
    }
}
