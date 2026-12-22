//! Session-scoped route receipts.
//!
//! A receipt is a warm-path hint. It never grants permission, replaces
//! revalidation, or stores browser credentials, tabs, page refs, or handles.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::types::BrowserProduct;

const DEFAULT_TTL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct RouteCacheKey {
    session: String,
    pid: i64,
    window_id: u64,
    product: BrowserProduct,
}

impl RouteCacheKey {
    pub(crate) fn new(session: &str, pid: i64, window_id: u64, product: BrowserProduct) -> Self {
        Self {
            session: session.to_owned(),
            pid,
            window_id,
            product,
        }
    }

    fn belongs_to_session(&self, session: &str) -> bool {
        self.session == session
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RouteCacheState {
    Cold,
    WarmCandidate,
}

impl RouteCacheState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Cold => "cold",
            Self::WarmCandidate => "warm_candidate",
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct RouteReceipt {
    expires_at: Instant,
}

#[derive(Debug)]
pub(crate) struct RouteCache {
    entries: std::sync::Mutex<HashMap<RouteCacheKey, RouteReceipt>>,
    ttl: Duration,
}

impl Default for RouteCache {
    fn default() -> Self {
        Self::with_ttl(DEFAULT_TTL)
    }
}

impl RouteCache {
    #[cfg(test)]
    pub(crate) fn with_ttl(ttl: Duration) -> Self {
        Self {
            entries: std::sync::Mutex::new(HashMap::new()),
            ttl,
        }
    }

    #[cfg(not(test))]
    fn with_ttl(ttl: Duration) -> Self {
        Self {
            entries: std::sync::Mutex::new(HashMap::new()),
            ttl,
        }
    }

    pub(crate) fn lookup(&self, key: &RouteCacheKey, now: Instant) -> RouteCacheState {
        let mut entries = self.entries.lock().unwrap();
        match entries.get(key).copied() {
            Some(receipt) if receipt.expires_at > now => RouteCacheState::WarmCandidate,
            Some(_) => {
                entries.remove(key);
                RouteCacheState::Cold
            }
            None => RouteCacheState::Cold,
        }
    }

    pub(crate) fn remember(&self, key: RouteCacheKey, now: Instant) {
        self.entries.lock().unwrap().insert(
            key,
            RouteReceipt {
                expires_at: now + self.ttl,
            },
        );
    }

    pub(crate) fn invalidate_session(&self, session: &str) {
        self.entries
            .lock()
            .unwrap()
            .retain(|key, _| !key.belongs_to_session(session));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> RouteCacheKey {
        RouteCacheKey::new("session", 42, 7, BrowserProduct::GoogleChrome)
    }

    #[test]
    fn cold_lookup_becomes_warm_after_receipt() {
        let cache = RouteCache::with_ttl(Duration::from_secs(5));
        let now = Instant::now();
        assert_eq!(cache.lookup(&key(), now), RouteCacheState::Cold);
        cache.remember(key(), now);
        assert_eq!(
            cache.lookup(&key(), now + Duration::from_millis(1)),
            RouteCacheState::WarmCandidate
        );
    }

    #[test]
    fn expired_receipts_fall_back_to_cold() {
        let cache = RouteCache::with_ttl(Duration::from_millis(10));
        let now = Instant::now();
        cache.remember(key(), now);
        assert_eq!(
            cache.lookup(&key(), now + Duration::from_millis(11)),
            RouteCacheState::Cold
        );
    }

    #[test]
    fn session_cleanup_drops_only_owned_receipts() {
        let cache = RouteCache::with_ttl(Duration::from_secs(5));
        let now = Instant::now();
        cache.remember(key(), now);
        cache.remember(
            RouteCacheKey::new("other", 42, 7, BrowserProduct::GoogleChrome),
            now,
        );
        cache.invalidate_session("session");
        assert_eq!(cache.lookup(&key(), now), RouteCacheState::Cold);
        assert_eq!(
            cache.lookup(
                &RouteCacheKey::new("other", 42, 7, BrowserProduct::GoogleChrome),
                now
            ),
            RouteCacheState::WarmCandidate
        );
    }

    #[test]
    fn cold_and_warm_lookup_benchmark() {
        let now = Instant::now();
        let iterations = 10_000u64;
        let cold_cache = RouteCache::with_ttl(Duration::from_secs(5));
        let cold_start = Instant::now();
        for pid in 0..iterations as i64 {
            let key = RouteCacheKey::new("bench", pid, 7, BrowserProduct::GoogleChrome);
            if cold_cache.lookup(&key, now) == RouteCacheState::Cold {
                cold_cache.remember(key, now);
            }
        }
        let cold = cold_start.elapsed();

        let warm_cache = RouteCache::with_ttl(Duration::from_secs(5));
        for pid in 0..iterations as i64 {
            warm_cache.remember(
                RouteCacheKey::new("bench", pid, 7, BrowserProduct::GoogleChrome),
                now,
            );
        }
        let warm_key = RouteCacheKey::new("bench", 42, 7, BrowserProduct::GoogleChrome);
        let warm_start = Instant::now();
        for _ in 0..iterations {
            std::hint::black_box(warm_cache.lookup(&warm_key, now));
        }
        let warm = warm_start.elapsed();
        println!(
            "route_cache_benchmark iterations={iterations} cold_ns={} warm_ns={} cold_avg_ns={} warm_avg_ns={}",
            cold.as_nanos(),
            warm.as_nanos(),
            cold.as_nanos() / iterations as u128,
            warm.as_nanos() / iterations as u128,
        );
    }
}
