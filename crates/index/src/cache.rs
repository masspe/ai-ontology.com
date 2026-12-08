// SPDX-License-Identifier: AGPL-3.0-or-later OR LicenseRef-Mediasoft-Commercial
// Copyright (C) 2026 Mediasoft & Cie S.A.
//
// This file is part of ai-ontology.com.
// Dual-licensed: AGPL-3.0-or-later OR a commercial license
// from Mediasoft & Cie S.A. See LICENSE and LICENSE-COMMERCIAL.md.

//! Vectors remembered on disk, keyed by the text they embed.
//!
//! A remote embedder costs a request per batch. The cache makes a start
//! free and a rebuild pay only for what changed. One file per embedder
//! (its `name()` and dimension are in the header: a new model is a new
//! cache), rows of `(hash of the text, vector)`; a zero vector — a request
//! that failed — is never kept, so the next rebuild asks again.
//!
//! Batches ask the provider only while [`CachedEmbedder::set_batches_online`]
//! says so — the vectors job in the server — so a start or an import never
//! spends: a text the cache does not know gets a zero vector (no score,
//! never a wrong one) until the next job. A single text (a question, one
//! sheet typed in) always asks.

use ahash::AHashMap;
use parking_lot::RwLock;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::embed::Embedder;

const MAGIC: &[u8; 8] = b"ONTEMB01";

pub struct CachedEmbedder {
    inner: Arc<dyn Embedder>,
    path: PathBuf,
    rows: RwLock<AHashMap<u64, Vec<f32>>>,
    dirty: AtomicBool,
    batches_online: AtomicBool,
}

fn key(text: &str) -> u64 {
    ahash::RandomState::with_seeds(0x5eed_0011, 0x5eed_0012, 0x5eed_0013, 0x5eed_0014)
        .hash_one(text)
}

impl CachedEmbedder {
    /// Opens `path` when it holds vectors of this embedder (same name and
    /// dimension); otherwise starts empty and overwrites it at `flush`.
    pub fn open(inner: Arc<dyn Embedder>, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let rows = Self::load(&path, &inner.name(), inner.dim()).unwrap_or_default();
        Self {
            inner,
            path,
            rows: RwLock::new(rows),
            dirty: AtomicBool::new(false),
            batches_online: AtomicBool::new(true),
        }
    }

    /// The embedder a cache file was written by and its dimension, read
    /// from the header alone: enough to rebuild that embedder without a
    /// probe. `None` for a missing or foreign file.
    pub fn header(path: &Path) -> Option<(String, usize)> {
        let bytes = std::fs::read(path).ok()?;
        let mut at = 0usize;
        let (name, dim) = Self::read_header(&bytes, &mut at)?;
        Some((name.to_string(), dim))
    }

    fn read_header<'a>(bytes: &'a [u8], at: &mut usize) -> Option<(&'a str, usize)> {
        let mut take = |n: usize| -> Option<&'a [u8]> {
            let s = bytes.get(*at..*at + n)?;
            *at += n;
            Some(s)
        };
        if take(8)? != MAGIC {
            return None;
        }
        let name_len = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
        let name = std::str::from_utf8(take(name_len)?).ok()?;
        let dim = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
        Some((name, dim))
    }

    /// Whether a batch may ask the provider for the texts it does not know.
    /// Off, a miss is a zero vector; a single text always asks.
    pub fn set_batches_online(&self, online: bool) {
        self.batches_online.store(online, Ordering::Release);
    }

    pub fn batches_online(&self) -> bool {
        self.batches_online.load(Ordering::Acquire)
    }

    fn load(path: &Path, name: &str, dim: usize) -> Option<AHashMap<u64, Vec<f32>>> {
        let bytes = std::fs::read(path).ok()?;
        let mut at = 0usize;
        let take = |at: &mut usize, n: usize| -> Option<&[u8]> {
            let s = bytes.get(*at..*at + n)?;
            *at += n;
            Some(s)
        };
        if Self::read_header(&bytes, &mut at)? != (name, dim) {
            return None;
        }
        let count = u64::from_le_bytes(take(&mut at, 8)?.try_into().ok()?) as usize;
        let mut rows = AHashMap::with_capacity(count);
        for _ in 0..count {
            let k = u64::from_le_bytes(take(&mut at, 8)?.try_into().ok()?);
            let raw = take(&mut at, dim * 4)?;
            let v: Vec<f32> = raw
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c))
                .collect();
            rows.insert(k, v);
        }
        Some(rows)
    }

    /// How many texts the cache knows.
    pub fn len(&self) -> usize {
        self.rows.read().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Writes the cache when something was added since the last write:
    /// a temporary file, then a rename, so a crash leaves the old one.
    pub fn save(&self) -> std::io::Result<()> {
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        let name = self.inner.name();
        let dim = self.inner.dim();
        let rows = self.rows.read();
        let mut out = Vec::with_capacity(32 + rows.len() * (8 + dim * 4));
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(name.len() as u32).to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&(dim as u32).to_le_bytes());
        out.extend_from_slice(&(rows.len() as u64).to_le_bytes());
        for (k, v) in rows.iter() {
            out.extend_from_slice(&k.to_le_bytes());
            for x in v {
                out.extend_from_slice(&x.to_le_bytes());
            }
        }
        drop(rows);
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, out)?;
        std::fs::rename(&tmp, &self.path)
    }

    fn remember(&self, text: &str, v: &[f32]) {
        if v.iter().any(|x| *x != 0.0) {
            self.rows.write().insert(key(text), v.to_vec());
            self.dirty.store(true, Ordering::Release);
        }
    }
}

impl Embedder for CachedEmbedder {
    fn dim(&self) -> usize {
        self.inner.dim()
    }

    fn name(&self) -> String {
        self.inner.name()
    }

    fn embed(&self, text: &str) -> Vec<f32> {
        if let Some(v) = self.rows.read().get(&key(text)) {
            return v.clone();
        }
        let v = self.inner.embed(text);
        self.remember(text, &v);
        v
    }

    fn embed_batch(&self, texts: &[&str]) -> Vec<Vec<f32>> {
        let mut out: Vec<Option<Vec<f32>>> = {
            let rows = self.rows.read();
            texts.iter().map(|t| rows.get(&key(t)).cloned()).collect()
        };
        let missing: Vec<usize> = (0..texts.len()).filter(|i| out[*i].is_none()).collect();
        if !missing.is_empty() && self.batches_online() {
            let asked: Vec<&str> = missing.iter().map(|&i| texts[i]).collect();
            let fresh = self.inner.embed_batch(&asked);
            for (i, v) in missing.into_iter().zip(fresh) {
                self.remember(texts[i], &v);
                out[i] = Some(v);
            }
        }
        let dim = self.dim();
        out.into_iter()
            .map(|v| v.unwrap_or_else(|| vec![0.0; dim]))
            .collect()
    }

    fn flush(&self) {
        if let Err(e) = self.save() {
            tracing::warn!(error = %e, path = %self.path.display(), "embedding cache not saved");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embed::HashEmbedder;
    use std::sync::atomic::AtomicUsize;

    /// Counts what it is asked, so a test sees what the cache spared.
    struct Counting(HashEmbedder, AtomicUsize);
    impl Embedder for Counting {
        fn dim(&self) -> usize {
            self.0.dim()
        }
        fn name(&self) -> String {
            "counting".into()
        }
        fn embed(&self, text: &str) -> Vec<f32> {
            self.1.fetch_add(1, Ordering::Relaxed);
            self.0.embed(text)
        }
    }

    fn counting() -> Arc<Counting> {
        Arc::new(Counting(HashEmbedder::new(8), AtomicUsize::new(0)))
    }

    #[test]
    fn a_text_is_embedded_once_and_survives_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("emb").join("counting.bin");
        let inner = counting();
        let cache = CachedEmbedder::open(inner.clone(), &path);
        let a = cache.embed("alpha");
        let again = cache.embed("alpha");
        assert_eq!(a, again);
        assert_eq!(inner.1.load(Ordering::Relaxed), 1);
        let batch = cache.embed_batch(&["alpha", "beta", "beta"]);
        assert_eq!(batch[0], a);
        assert_eq!(batch[1], batch[2]);
        assert_eq!(
            inner.1.load(Ordering::Relaxed),
            3,
            "two misses in the batch"
        );
        assert_eq!(cache.len(), 2);
        cache.flush();
        cache.save().unwrap();
        assert!(path.exists());

        let inner2 = counting();
        let reopened = CachedEmbedder::open(inner2.clone(), &path);
        assert_eq!(reopened.len(), 2);
        assert!(!reopened.is_empty());
        assert_eq!(reopened.embed("beta"), batch[1]);
        assert_eq!(inner2.1.load(Ordering::Relaxed), 0, "served from disk");
    }

    #[test]
    fn the_header_names_the_embedder_and_batches_can_be_kept_offline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.bin");
        assert_eq!(CachedEmbedder::header(&path), None, "no file yet");
        let inner = counting();
        let cache = CachedEmbedder::open(inner.clone(), &path);
        let known = cache.embed("alpha");
        cache.save().unwrap();
        assert_eq!(CachedEmbedder::header(&path), Some(("counting".into(), 8)));
        std::fs::write(dir.path().join("x.bin"), b"nonsense").unwrap();
        assert_eq!(CachedEmbedder::header(&dir.path().join("x.bin")), None);

        // Offline, a batch serves what it knows and zeros the rest without
        // a request; a single text still asks.
        cache.set_batches_online(false);
        assert!(!cache.batches_online());
        let asked = inner.1.load(Ordering::Relaxed);
        let batch = cache.embed_batch(&["alpha", "beta"]);
        assert_eq!(batch[0], known);
        assert_eq!(batch[1], vec![0.0; 8]);
        assert_eq!(inner.1.load(Ordering::Relaxed), asked, "no request offline");
        assert_eq!(cache.len(), 1, "a zero vector is not kept");
        assert_ne!(cache.embed("beta"), vec![0.0; 8]);
        assert_eq!(inner.1.load(Ordering::Relaxed), asked + 1);
        cache.set_batches_online(true);
        assert!(cache.batches_online());
    }

    #[test]
    fn another_embedder_or_dimension_starts_a_fresh_cache() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.bin");
        let cache = CachedEmbedder::open(counting(), &path);
        cache.embed("x");
        cache.save().unwrap();
        let other = CachedEmbedder::open(Arc::new(HashEmbedder::new(8)), &path);
        assert!(other.is_empty(), "a different name is a different cache");
        let other_dim = CachedEmbedder::open(
            Arc::new(Counting(HashEmbedder::new(4), AtomicUsize::new(0))),
            &path,
        );
        assert!(other_dim.is_empty());
        // Garbage on disk is ignored, not an error.
        std::fs::write(&path, b"nonsense").unwrap();
        assert!(CachedEmbedder::open(counting(), &path).is_empty());
    }

    #[test]
    fn a_zero_vector_is_not_kept_and_an_unchanged_cache_is_not_rewritten() {
        struct Zero;
        impl Embedder for Zero {
            fn dim(&self) -> usize {
                3
            }
            fn embed(&self, _: &str) -> Vec<f32> {
                vec![0.0; 3]
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("z.bin");
        let cache = CachedEmbedder::open(Arc::new(Zero), &path);
        assert_eq!(cache.embed("x"), vec![0.0; 3]);
        assert!(cache.is_empty());
        cache.save().unwrap();
        assert!(!path.exists(), "nothing to write");
    }
}
