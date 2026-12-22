//! Caché comprimida de fotogramas reproducidos (LZ4 en RAM con presupuesto LRU y proxy 1/2 res).

use std::collections::HashMap;

pub const DEFAULT_PLAYBACK_CACHE_MB: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CacheKey {
    pub frame: i32,
    pub serial: u64,
    pub camera_preview: bool,
    pub onion_hash: u64,
    pub visual_hash: u64,
    pub half_res: bool,
}

struct CachedFrame {
    lz4_data: Vec<u8>,
    w: u32,
    h: u32,
    tick: u64,
}

pub struct PlaybackCache {
    pub enabled: bool,
    pub half_res: bool,
    pub budget_bytes: usize,
    entries: HashMap<CacheKey, CachedFrame>,
    total_bytes: usize,
    tick: u64,
}

impl Default for PlaybackCache {
    fn default() -> Self {
        Self {
            enabled: true,
            half_res: false,
            budget_bytes: DEFAULT_PLAYBACK_CACHE_MB * 1024 * 1024,
            entries: HashMap::new(),
            total_bytes: 0,
            tick: 0,
        }
    }
}

impl PlaybackCache {
    pub fn with_budget(budget_bytes: usize) -> Self {
        Self { budget_bytes, ..Self::default() }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
    }

    pub fn stats(&self) -> (usize, usize, usize) {
        (self.entries.len(), self.total_bytes, self.budget_bytes)
    }

    pub fn prune_stale(&mut self, current_serial: u64) {
        let mut freed = 0usize;
        self.entries.retain(|k, v| {
            let keep = k.serial == current_serial;
            if !keep {
                freed += v.lz4_data.len();
            }
            keep
        });
        self.total_bytes = self.total_bytes.saturating_sub(freed);
    }

    pub fn get(&mut self, key: CacheKey, out_rgba: &mut [u8], doc_w: u32, doc_h: u32) -> bool {
        if !self.enabled || out_rgba.len() != (doc_w as usize * doc_h as usize * 4) {
            return false;
        }
        self.tick += 1;
        let tick = self.tick;
        let Some(entry) = self.entries.get_mut(&key) else {
            return false;
        };
        entry.tick = tick;
        let Ok(raw) = lz4_flex::decompress_size_prepended(&entry.lz4_data) else {
            return false;
        };
        if entry.w == doc_w && entry.h == doc_h {
            if raw.len() != out_rgba.len() {
                return false;
            }
            out_rgba.copy_from_slice(&raw);
            return true;
        }
        // Proxy 1/2 resolución: reescalado rápido 2x al búfer de salida.
        let (sw, sh) = (entry.w as usize, entry.h as usize);
        if raw.len() != sw * sh * 4 || sw == 0 || sh == 0 {
            return false;
        }
        let dw = doc_w as usize;
        for y in 0..doc_h as usize {
            let sy = (y / 2).min(sh - 1);
            let srow = sy * sw;
            let drow = y * dw;
            for x in 0..dw {
                let sx = (x / 2).min(sw - 1);
                let si = (srow + sx) * 4;
                let di = (drow + x) * 4;
                out_rgba[di..di + 4].copy_from_slice(&raw[si..si + 4]);
            }
        }
        true
    }

    pub fn put(&mut self, key: CacheKey, rgba: &[u8], doc_w: u32, doc_h: u32) {
        if !self.enabled || self.budget_bytes == 0 || doc_w == 0 || doc_h == 0 {
            return;
        }
        if rgba.len() != doc_w as usize * doc_h as usize * 4 {
            return;
        }
        let (cw, ch, src): (u32, u32, std::borrow::Cow<'_, [u8]>) = if key.half_res && doc_w >= 2 && doc_h >= 2 {
            let hw = doc_w.div_ceil(2);
            let hh = doc_h.div_ceil(2);
            let mut down = vec![0u8; (hw as usize) * (hh as usize) * 4];
            for y in 0..hh as usize {
                let sy = (y * 2).min(doc_h as usize - 1);
                for x in 0..hw as usize {
                    let sx = (x * 2).min(doc_w as usize - 1);
                    let si = (sy * doc_w as usize + sx) * 4;
                    let di = (y * hw as usize + x) * 4;
                    down[di..di + 4].copy_from_slice(&rgba[si..si + 4]);
                }
            }
            (hw, hh, std::borrow::Cow::Owned(down))
        } else {
            (doc_w, doc_h, std::borrow::Cow::Borrowed(rgba))
        };

        let lz4_data = lz4_flex::compress_prepend_size(&src);
        let sz = lz4_data.len();
        if sz > self.budget_bytes {
            return;
        }
        if let Some(old) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(old.lz4_data.len());
        }
        self.tick += 1;
        self.total_bytes += sz;
        self.entries.insert(key, CachedFrame { lz4_data, w: cw, h: ch, tick: self.tick });

        while self.total_bytes > self.budget_bytes {
            let Some(oldest) = self.entries.iter().min_by_key(|(_, v)| v.tick).map(|(k, _)| *k) else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.lz4_data.len());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(frame: i32, serial: u64, half_res: bool) -> CacheKey {
        CacheKey { frame, serial, camera_preview: false, onion_hash: 0, visual_hash: 0, half_res }
    }

    #[test]
    fn put_get_exact_and_half_res() {
        let mut cache = PlaybackCache::default();
        let (w, h) = (16u32, 16u32);
        let src: Vec<u8> = (0..(w * h * 4) as usize).map(|i| (i % 251) as u8).collect();
        let k1 = key(1, 10, false);
        cache.put(k1, &src, w, h);
        let mut out = vec![0u8; src.len()];
        assert!(cache.get(k1, &mut out, w, h));
        assert_eq!(out, src);

        // Cambio de serial = fallo de caché.
        assert!(!cache.get(key(1, 11, false), &mut out, w, h));

        // 1/2 resolución.
        let k2 = key(2, 10, true);
        cache.put(k2, &src, w, h);
        let mut out2 = vec![0u8; src.len()];
        assert!(cache.get(k2, &mut out2, w, h));
        assert_eq!(&out2[..4], &src[..4]);
    }

    #[test]
    fn lru_eviction_respects_budget() {
        let (w, h) = (64u32, 64u32);
        let mut frame_a = vec![0u8; (w * h * 4) as usize];
        for (i, b) in frame_a.iter_mut().enumerate() {
            *b = ((i * 37) ^ (i >> 3)) as u8;
        }
        let mut frame_b = frame_a.clone();
        frame_b[0] ^= 0xff;
        let sample_len = lz4_flex::compress_prepend_size(&frame_a).len();
        let mut cache = PlaybackCache::with_budget(sample_len + 64);
        cache.put(key(1, 1, false), &frame_a, w, h);
        cache.put(key(2, 1, false), &frame_b, w, h);
        assert!(cache.stats().1 <= cache.stats().2);
        let mut out = vec![0u8; frame_a.len()];
        assert!(!cache.get(key(1, 1, false), &mut out, w, h));
        assert!(cache.get(key(2, 1, false), &mut out, w, h));
    }
}
