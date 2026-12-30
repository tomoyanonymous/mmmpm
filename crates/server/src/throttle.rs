//! Limits for how often and how much one author or one computer can send
//!
//! The counters are only in memory. They start again with the server, which is one process.

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Number of remembered counters after which those that have recovered are dropped
const MAX_IDLE_COUNTERS: usize = 10_000;
/// Number of releases that the server receives at the same time. Each needs disk space and a
/// connection to the database.
pub const MAX_UPLOADS: usize = 8;
/// Number of these places that one network address can use
const MAX_UPLOADS_OF_SENDER: usize = 2;

/// Something that is limited. New names and releases have the limits of crates.io.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    /// Register a name, for each key
    NewName,
    /// Change the keys of a name, for each name
    NextNameRecord,
    /// Publish a release, for each name
    Release,
    /// Publish a yank statement, for each name
    Yank,
    /// Send any request that can change something, for each network address
    Request,
}

impl Action {
    /// Number of actions without a pause, and the time after which one more is possible
    fn rate(self) -> (u32, Duration) {
        match self {
            Self::NewName => (5, Duration::from_secs(10 * 60)),
            Self::NextNameRecord => (10, Duration::from_secs(10 * 60)),
            Self::Release => (30, Duration::from_secs(60)),
            Self::Yank => (100, Duration::from_secs(60)),
            Self::Request => (100, Duration::from_secs(2)),
        }
    }
}

#[derive(Debug, Default)]
pub struct Throttle {
    /// Time at which a counter has completely recovered
    recovered: Mutex<HashMap<(Action, String), Instant>>,
    /// Names for which a release is being received, with the address of the sender
    uploads: Mutex<BTreeMap<String, Option<String>>>,
}

impl Throttle {
    /// Count an action, or tell after which time it is possible.
    pub fn take(&self, action: Action, who: &str) -> Result<(), Duration> {
        self.take_at(action, who, Instant::now())
    }

    fn take_at(&self, action: Action, who: &str, now: Instant) -> Result<(), Duration> {
        let (burst, interval) = action.rate();
        let mut recovered = lock(&self.recovered);
        if recovered.len() > MAX_IDLE_COUNTERS {
            recovered.retain(|_, time| *time > now);
        }
        let key = (action, who.to_string());
        let next = recovered.get(&key).map_or(now, |time| now.max(*time)) + interval;
        let wait = next.duration_since(now).saturating_sub(interval * burst);
        if wait.is_zero() {
            recovered.insert(key, next);
            Ok(())
        } else {
            Err(wait)
        }
    }

    /// Reserve one of the places for uploads, or return `None` if there is none, if the sender
    /// already uses several, or if another release of the name is being received.
    pub fn start_upload(self: &Arc<Self>, name: &str, sender: Option<String>) -> Option<Upload> {
        let mut uploads = lock(&self.uploads);
        let same_sender = uploads
            .values()
            .filter(|other| other.is_some() && **other == sender)
            .count();
        if uploads.len() >= MAX_UPLOADS
            || same_sender >= MAX_UPLOADS_OF_SENDER
            || uploads.contains_key(name)
        {
            return None;
        }
        uploads.insert(name.to_string(), sender);
        Some(Upload {
            throttle: self.clone(),
            name: name.to_string(),
        })
    }
}

/// Place for an upload, which is free again when this is dropped
#[derive(Debug)]
pub struct Upload {
    throttle: Arc<Throttle>,
    name: String,
}

impl Drop for Upload {
    fn drop(&mut self) {
        lock(&self.throttle.uploads).remove(&self.name);
    }
}

/// The data stays consistent even if a thread panicked, because every change is a single step.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Text that stands for one computer. In IPv6, one customer has at least a /64 network.
pub fn network(address: IpAddr) -> String {
    match address.to_canonical() {
        IpAddr::V4(address) => address.to_string(),
        IpAddr::V6(address) => {
            let [a, b, c, d, ..] = address.segments();
            format!("{a:x}:{b:x}:{c:x}:{d:x}::/64")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counter_recovers_with_time() {
        let throttle = Throttle::default();
        let start = Instant::now();
        let take = |who, minutes: u64| {
            let now = start + Duration::from_secs(minutes * 60);
            throttle.take_at(Action::NewName, who, now)
        };
        assert!((0..5).all(|_| take("a", 0).is_ok()));
        assert_eq!(take("a", 0), Err(Duration::from_secs(600)));
        assert_eq!(take("a", 4), Err(Duration::from_secs(360)));
        assert!(take("b", 4).is_ok());
        assert!(take("a", 10).is_ok());
        assert!(take("a", 10).is_err());
        // After a long time, there are not more than at the start.
        assert!((0..5).all(|_| take("a", 1000).is_ok()));
        assert!(take("a", 1000).is_err());
    }

    #[test]
    fn uploads_are_limited() {
        let throttle = Arc::new(Throttle::default());
        let start = |name: &str, sender: &str| throttle.start_upload(name, Some(sender.into()));
        let first = start("a", "x");
        let second = start("b", "x");
        assert!(first.is_some() && second.is_some());
        assert!(start("a", "y").is_none());
        assert!(start("c", "x").is_none());
        let others: Vec<_> = (2..MAX_UPLOADS)
            .map(|i| start(&i.to_string(), &i.to_string()))
            .collect();
        assert!(others.iter().all(Option::is_some));
        assert!(start("c", "y").is_none());
        drop(first);
        assert!(start("c", "x").is_some());
    }

    #[test]
    fn addresses_of_one_network_count_together() {
        let network = |text: &str| network(text.parse().unwrap());
        assert_eq!(network("2001:db8:1:2:3::4"), network("2001:db8:1:2:5::6"));
        assert_ne!(network("2001:db8:1:2::1"), network("2001:db8:1:3::1"));
        assert_ne!(network("192.0.2.1"), network("192.0.2.2"));
        assert_eq!(network("::ffff:192.0.2.1"), "192.0.2.1");
    }
}
