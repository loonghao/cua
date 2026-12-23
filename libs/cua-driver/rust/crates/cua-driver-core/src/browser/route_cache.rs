// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cua AI, Inc.

//! A bounded index into the existing session store. No socket is kept alive
//! and no page content, URL, DOM reference or grant is copied into the index.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use super::cdp_ws::CdpConnection;
use super::store::{BrowserStore, TargetRecord};
use super::types::{BindingQuality, BrowserProduct};

const TTL: Duration = Duration::from_secs(5);
const CAPACITY: usize = 128;

#[derive(PartialEq, Eq, Hash)]
pub(super) struct RouteCacheKey {
    session: String,
    pid: i64,
    window_id: u64,
}

impl RouteCacheKey {
    pub(super) fn new(session: &str, pid: i64, window_id: u64) -> Self {
        Self {
            session: session.to_owned(),
            pid,
            window_id,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RouteCacheState {
    Cold,
    Reused,
}

impl RouteCacheState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Cold => "cold",
            Self::Reused => "reused",
        }
    }
}

pub(super) struct Receipt {
    expires: Instant,
    target: String,
    product: BrowserProduct,
    connection: Weak<CdpConnection>,
}

#[derive(Default)]
pub(super) struct RouteCache {
    entries: Mutex<HashMap<RouteCacheKey, Receipt>>,
}

impl RouteCache {
    // Consume the hint before discovery. Failure or cancellation leaves it cold.
    pub(super) fn take(&self, key: &RouteCacheKey) -> Option<Receipt> {
        self.entries
            .lock()
            .unwrap()
            .remove(key)
            .filter(|r| r.expires > Instant::now())
    }

    pub(super) fn bind(
        &self,
        store: &BrowserStore,
        key: RouteCacheKey,
        previous: Option<Receipt>,
        product: BrowserProduct,
        connection: &Arc<CdpConnection>,
        mut fresh: TargetRecord,
    ) -> (String, RouteCacheState) {
        let now = Instant::now();
        let socket = Arc::downgrade(connection);
        let eligible =
            fresh.quality == BindingQuality::Exact && fresh.fingerprint.start_time.is_some();
        let reused = previous
            .filter(|r| {
                eligible && now < r.expires && product == r.product && r.connection.ptr_eq(&socket)
            })
            .and_then(|receipt| {
                let mut matched = false;
                store.update_target(&key.session, &receipt.target, |old| {
                    if !same_binding(old, &fresh) {
                        return;
                    }
                    // Keep the public binding IDs only. Every observation, including
                    // a same-URL reload, starts with an empty snapshot namespace.
                    for tab in old.tabs.values_mut() {
                        tab.snapshots.clear();
                    }
                    matched = true;
                });
                matched.then_some(receipt.target)
            });
        let (target, state) = if let Some(id) = reused {
            (id, RouteCacheState::Reused)
        } else {
            fresh.tabs = fresh
                .tabs
                .into_values()
                .map(|mut tab| {
                    tab.tab_id = store.mint_tab_id();
                    (tab.tab_id.clone(), tab)
                })
                .collect();
            (
                store.mint_target(&key.session, fresh),
                RouteCacheState::Cold,
            )
        };
        if eligible {
            let mut entries = self.entries.lock().unwrap();
            if entries.len() >= CAPACITY {
                entries.retain(|_, r| now < r.expires && r.connection.strong_count() > 0);
            }
            if entries.len() >= CAPACITY {
                entries.clear();
            }
            entries.insert(
                key,
                Receipt {
                    target: target.clone(),
                    product,
                    connection: socket,
                    expires: now + TTL,
                },
            );
        }
        (target, state)
    }

    pub(super) fn invalidate_session(&self, session: &str) {
        self.entries
            .lock()
            .unwrap()
            .retain(|key, _| key.session != session);
    }
}

// Both records were produced by full discovery. The current store record
// must still describe the exact same endpoint, profile grant and tab set.
fn same_binding(old: &TargetRecord, new: &TargetRecord) -> bool {
    old.quality == BindingQuality::Exact
        && old.pid == new.pid
        && old.fingerprint == new.fingerprint
        && old.window_id == new.window_id
        && old.native_bounds == new.native_bounds
        && old.native_title == new.native_title
        && old.ws_url == new.ws_url
        && old.endpoint_owner_pid == new.endpoint_owner_pid
        && old.endpoint_transport == new.endpoint_transport
        && old.endpoint_access_class == new.endpoint_access_class
        && old.generation == new.generation
        && old.transport_session == new.transport_session
        && old.cdp_target_id == new.cdp_target_id
        && old.cdp_window_id == new.cdp_window_id
        && old.tabs.len() == new.tabs.len()
        && old.tabs.values().zip(new.tabs.values()).all(|(a, b)| {
            a.cdp_target_id == b.cdp_target_id
                && a.url == b.url
                && a.title == b.title
                && a.active == b.active
                && a.generation == b.generation
        })
}

#[cfg(test)]
#[path = "route_cache_tests.rs"]
mod tests;
