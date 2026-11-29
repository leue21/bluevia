//! Shared exclusive ownership for native resources across independently discovered handles.

use crate::{Error, ErrorKind, Result};
use std::{
    collections::HashSet,
    hash::Hash,
    sync::{Arc, Mutex},
};

pub struct LeaseSet<K>(Arc<Mutex<HashSet<K>>>);

impl<K> Default for LeaseSet<K> {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(HashSet::new())))
    }
}

impl<K> Clone for LeaseSet<K> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<K: Clone + Eq + Hash> LeaseSet<K> {
    pub fn acquire(&self, key: K) -> Result<Lease<K>> {
        let mut active = self
            .0
            .lock()
            .map_err(|_| Error::new(ErrorKind::Backend, "ownership lock poisoned"))?;
        if !active.insert(key.clone()) {
            return Err(Error::new(ErrorKind::Busy, "resource already in use"));
        }
        Ok(Lease {
            active: self.0.clone(),
            key,
        })
    }
}

/// Held through acquisition and use; dropping a cancelled operation releases ownership.
pub struct Lease<K: Eq + Hash> {
    active: Arc<Mutex<HashSet<K>>>,
    key: K,
}

impl<K: Eq + Hash> Drop for Lease<K> {
    fn drop(&mut self) {
        // Even after poisoning, release our key rather than strand ownership forever.
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future::Future,
        task::{Context, Poll, Waker},
    };

    #[test]
    fn cloned_sets_share_ownership_but_different_keys_are_independent() {
        let set = LeaseSet::default();
        let other = set.clone();
        let first = set.acquire(1).unwrap();
        let _second = other.acquire(2).unwrap();
        assert_eq!(other.acquire(1).err().unwrap().kind, ErrorKind::Busy);
        drop(first);
        assert!(other.acquire(1).is_ok());
    }

    #[test]
    fn cancellation_releases_lease_acquired_before_await() {
        let set = LeaseSet::default();
        let mut pending = Box::pin(async {
            let _lease = set.acquire(1).unwrap();
            std::future::pending::<()>().await;
        });
        let mut context = Context::from_waker(Waker::noop());
        assert_eq!(pending.as_mut().poll(&mut context), Poll::Pending);
        assert_eq!(set.acquire(1).err().unwrap().kind, ErrorKind::Busy);
        drop(pending);
        assert!(set.acquire(1).is_ok());
    }

    #[test]
    fn failed_acquisition_work_releases_lease() {
        let set = LeaseSet::default();
        let operation = || -> Result<()> {
            let _lease = set.acquire(1)?;
            Err(Error::new(ErrorKind::Backend, "injected failure"))
        };
        assert!(operation().is_err());
        assert!(set.acquire(1).is_ok());
    }
}
