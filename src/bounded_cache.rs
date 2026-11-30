//! Bộ nhớ đệm khoá chuỗi có TRẦN số mục + hạn dùng (TTL), dùng lại cho mọi cache sống lâu
//! (quy tắc tài nguyên §1: cache luôn có trần và giải phóng mục cũ).
//!
//! - Đạt trần: bỏ mục hết hạn trước; nếu vẫn đầy thì bỏ mục CŨ NHẤT (theo thời điểm ghi).
//! - `get*` coi mục hết hạn như không có và xoá luôn.
//! - `remove_prefix` dọn theo tiền tố khoá (vd `"{uid}|"`) khi đăng xuất / xoá / đổi tài khoản.
//!
//! Không tự khoá: bọc trong `Mutex<BoundedCache<V>>`; không giữ guard qua `.await`.
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

pub(crate) struct BoundedCache<V> {
    map: HashMap<String, (Instant, V)>,
    max_entries: usize,
    ttl: Duration,
}

#[allow(dead_code)]
impl<V> BoundedCache<V> {
    /// `max_entries` tối thiểu 1 (0 được nâng lên 1 để không bao giờ giữ vô hạn hay mất mục vừa ghi).
    pub(crate) fn new(max_entries: usize, ttl: Duration) -> Self {
        Self { map: HashMap::new(), max_entries: max_entries.max(1), ttl }
    }

    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub(crate) fn capacity_limit(&self) -> usize {
        self.max_entries
    }

    fn fresh(at: Instant, now: Instant, ttl: Duration) -> bool {
        now.saturating_duration_since(at) < ttl
    }

    /// Lấy mục còn hạn (xoá mục hết hạn nếu gặp).
    pub(crate) fn get(&mut self, key: &str) -> Option<&V> {
        self.get_at(key, Instant::now())
    }

    pub(crate) fn get_at(&mut self, key: &str, now: Instant) -> Option<&V> {
        let ttl = self.ttl;
        let fresh = match self.map.get(key) {
            None => return None,
            Some((at, _)) => Self::fresh(*at, now, ttl),
        };
        if !fresh {
            self.map.remove(key);
            return None;
        }
        self.map.get(key).map(|(_, value)| value)
    }

    /// Bỏ mục hết hạn; trả số mục đã bỏ.
    pub(crate) fn purge_expired(&mut self) -> usize {
        self.purge_expired_at(Instant::now())
    }

    pub(crate) fn purge_expired_at(&mut self, now: Instant) -> usize {
        let ttl = self.ttl;
        let before = self.map.len();
        self.map.retain(|_, (at, _)| Self::fresh(*at, now, ttl));
        before - self.map.len()
    }

    pub(crate) fn insert(&mut self, key: String, value: V) {
        self.insert_at(key, value, Instant::now());
    }

    pub(crate) fn insert_at(&mut self, key: String, value: V, now: Instant) {
        self.purge_expired_at(now);
        if !self.map.contains_key(&key) {
            while self.map.len() >= self.max_entries {
                let oldest = self
                    .map
                    .iter()
                    .min_by_key(|entry| entry.1 .0)
                    .map(|(k, _)| k.clone());
                match oldest {
                    Some(k) => {
                        self.map.remove(&k);
                    }
                    None => break,
                }
            }
        }
        self.map.insert(key, (now, value));
    }

    pub(crate) fn remove(&mut self, key: &str) -> Option<V> {
        self.map.remove(key).map(|(_, value)| value)
    }

    pub(crate) fn clear(&mut self) {
        self.map.clear();
    }

    /// Giữ lại mục thoả `keep`; trả số mục đã bỏ.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&str, &V) -> bool) -> usize {
        let before = self.map.len();
        self.map.retain(|k, (_, v)| keep(k.as_str(), v));
        before - self.map.len()
    }

    /// Bỏ mọi mục có khoá bắt đầu bằng `prefix` (vd `"{uid}|"`); trả số mục đã bỏ.
    /// Tiền tố rỗng KHÔNG xoá gì (tránh vô tình xoá sạch do uid rỗng).
    pub(crate) fn remove_prefix(&mut self, prefix: &str) -> usize {
        if prefix.is_empty() {
            return 0;
        }
        self.retain(|k, _| !k.starts_with(prefix))
    }
}

impl<V: Clone> BoundedCache<V> {
    pub(crate) fn get_cloned(&mut self, key: &str) -> Option<V> {
        self.get_at(key, Instant::now()).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TTL: Duration = Duration::from_secs(10);

    #[test]
    fn cap_evicts_oldest_entry() {
        let mut cache: BoundedCache<u32> = BoundedCache::new(3, TTL);
        let t0 = Instant::now();
        for (n, key) in ["a", "b", "c"].iter().enumerate() {
            let step: u64 = n as u64;
            cache.insert_at((*key).to_owned(), n as u32, t0 + Duration::from_secs(step));
        }
        assert_eq!(cache.len(), 3);
        cache.insert_at("d".to_owned(), 9, t0 + Duration::from_secs(3));
        assert_eq!(cache.len(), 3);
        let now = t0 + Duration::from_secs(4);
        assert!(cache.get_at("a", now).is_none(), "mục cũ nhất phải bị bỏ");
        assert_eq!(cache.get_at("b", now), Some(&1));
        assert_eq!(cache.get_at("d", now), Some(&9));
    }

    #[test]
    fn many_inserts_never_exceed_cap() {
        let mut cache: BoundedCache<usize> = BoundedCache::new(8, TTL);
        let t0 = Instant::now();
        for n in 0_usize..1000_usize {
            cache.insert_at(format!("k{n}"), n, t0 + Duration::from_millis(n as u64));
            assert!(cache.len() <= 8);
        }
        assert_eq!(cache.len(), 8);
        assert!(cache.capacity_limit() == 8);
    }

    #[test]
    fn overwrite_same_key_does_not_evict_others() {
        let mut cache: BoundedCache<u32> = BoundedCache::new(2, TTL);
        let t0 = Instant::now();
        cache.insert_at("a".to_owned(), 1, t0);
        cache.insert_at("b".to_owned(), 2, t0 + Duration::from_secs(1));
        cache.insert_at("a".to_owned(), 3, t0 + Duration::from_secs(2));
        assert_eq!(cache.len(), 2);
        let now = t0 + Duration::from_secs(3);
        assert_eq!(cache.get_at("a", now), Some(&3));
        assert_eq!(cache.get_at("b", now), Some(&2));
    }

    #[test]
    fn expired_entries_are_dropped_on_get_and_insert() {
        let mut cache: BoundedCache<u32> = BoundedCache::new(10, TTL);
        let t0 = Instant::now();
        cache.insert_at("a".to_owned(), 1, t0);
        cache.insert_at("b".to_owned(), 2, t0 + Duration::from_secs(5));
        assert_eq!(cache.get_at("a", t0 + Duration::from_secs(9)), Some(&1));
        // đúng hạn (elapsed == ttl) coi là hết hạn, khớp `elapsed() < TTL` cũ.
        assert!(cache.get_at("a", t0 + TTL).is_none());
        assert_eq!(cache.len(), 1, "get phải xoá mục hết hạn");
        cache.insert_at("c".to_owned(), 3, t0 + Duration::from_secs(16));
        assert_eq!(cache.len(), 1, "insert phải dọn mục hết hạn (b hết hạn ở giây 15)");
        assert_eq!(cache.get_at("c", t0 + Duration::from_secs(17)), Some(&3));
    }

    #[test]
    fn full_cache_prefers_dropping_expired_over_live() {
        let mut cache: BoundedCache<u32> = BoundedCache::new(2, TTL);
        let t0 = Instant::now();
        cache.insert_at("old".to_owned(), 1, t0);
        cache.insert_at("live".to_owned(), 2, t0 + Duration::from_secs(8));
        cache.insert_at("new".to_owned(), 3, t0 + Duration::from_secs(11));
        let now = t0 + Duration::from_secs(12);
        assert!(cache.get_at("old", now).is_none());
        assert_eq!(cache.get_at("live", now), Some(&2));
        assert_eq!(cache.get_at("new", now), Some(&3));
    }

    #[test]
    fn clear_and_remove() {
        let mut cache: BoundedCache<u32> = BoundedCache::new(4, TTL);
        cache.insert("a".to_owned(), 1);
        cache.insert("b".to_owned(), 2);
        assert_eq!(cache.remove("a"), Some(1));
        assert_eq!(cache.remove("a"), None);
        assert_eq!(cache.get_cloned("b"), Some(2));
        cache.clear();
        assert!(cache.is_empty());
    }

    #[test]
    fn remove_prefix_only_drops_that_uid() {
        let mut cache: BoundedCache<u32> = BoundedCache::new(16, TTL);
        cache.insert("12|dev|host".to_owned(), 1);
        cache.insert("12|dev2|host".to_owned(), 2);
        cache.insert("123|dev|host".to_owned(), 3);
        cache.insert("9|dev|host".to_owned(), 4);
        assert_eq!(cache.remove_prefix("12|"), 2);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get_cloned("123|dev|host"), Some(3));
        assert_eq!(cache.get_cloned("9|dev|host"), Some(4));
        assert_eq!(cache.remove_prefix(""), 0, "tiền tố rỗng không được xoá gì");
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn retain_by_predicate_and_zero_cap_is_clamped() {
        let mut cache: BoundedCache<u32> = BoundedCache::new(0, TTL);
        assert_eq!(cache.capacity_limit(), 1);
        cache.insert("a".to_owned(), 1);
        cache.insert("b".to_owned(), 2);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.retain(|_, v| *v != 2), 1);
        assert!(cache.is_empty());
    }
}
