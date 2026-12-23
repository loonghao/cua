// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cua AI, Inc.

use super::*;

#[test]
fn expiry_session_end_and_repeated_lookups_cannot_recover_consumed_hints() {
    let cache = RouteCache::default();
    let now = Instant::now();
    let key = |session| RouteCacheKey::new(session, 42, 7);
    for (session, expires) in [("old", now), ("ending", now + TTL), ("current", now + TTL)] {
        cache.entries.lock().unwrap().insert(
            key(session),
            Receipt {
                expires,
                target: "target".into(),
                product: BrowserProduct::GoogleChrome,
                connection: Weak::new(),
            },
        );
    }
    cache.invalidate_session("ending");
    assert!(cache.take(&key("old")).is_none());
    assert!(cache.take(&key("ending")).is_none());
    assert!(cache.take(&key("current")).is_some());
    assert!(cache.take(&key("current")).is_none());
    assert!(cache.entries.lock().unwrap().is_empty());
}
