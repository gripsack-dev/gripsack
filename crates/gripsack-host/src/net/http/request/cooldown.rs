//! Spec: docs/spec/store.md
//!
//! What a server said about waiting, and the hosts this client still waits
//! for.

use super::super::failure::HttpFailureKind;
use super::super::retry_budget::RetryRefusal;
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauten::cap::MonotonicClock;

#[derive(Clone, Copy)]
pub(super) struct Cooldown {
    pub until: Option<Instant>,
    pub kind: HttpFailureKind,
}

#[derive(Clone, Copy)]
pub(super) enum ServerDelay {
    None,
    Minimum(Duration),
    Unknown,
}

pub(super) fn delay_from_headers(
    response: &ureq::Response,
    primary: bool,
    limited: bool,
    now: SystemTime,
) -> ServerDelay {
    let mut wait = None;
    if let Some(value) = response.header("retry-after") {
        wait = match value.trim().parse::<u64>() {
            Ok(seconds) => Some(Duration::from_secs(seconds)),
            Err(_) => match httpdate::parse_http_date(value) {
                Ok(time) => Some(time.duration_since(now).unwrap_or_default()),
                Err(_) => return ServerDelay::Unknown,
            },
        };
    }
    if primary {
        let Some(reset) = response
            .header("x-ratelimit-reset")
            .and_then(|text| text.parse::<u64>().ok())
            .and_then(|seconds| UNIX_EPOCH.checked_add(Duration::from_secs(seconds)))
        else {
            return ServerDelay::Unknown;
        };
        let reset_wait = reset.duration_since(now).unwrap_or_default();
        wait = Some(wait.map_or(reset_wait, |previous: Duration| previous.max(reset_wait)));
    }
    match wait {
        Some(wait) => ServerDelay::Minimum(wait),
        None if limited => ServerDelay::Minimum(Duration::from_secs(60)),
        None => ServerDelay::None,
    }
}

/// The restriction of each host that has one.
#[derive(Default)]
pub(in super::super) struct Cooldowns {
    pub(super) hosts: Mutex<BTreeMap<String, Cooldown>>,
}

impl Cooldowns {
    /// The restriction on `url`'s host that still holds.
    pub(super) fn active(
        &self,
        url: &str,
        deadline: Instant,
        clock: MonotonicClock,
    ) -> Result<Option<Cooldown>, RetryRefusal> {
        let Some((host, _)) = super::super::host_port(url) else {
            return Ok(None);
        };
        let mut hosts = self
            .hosts
            .try_lock_until(deadline)
            .ok_or(RetryRefusal::Deadline)?;
        let Some(cooldown) = hosts.get(&host).copied() else {
            return Ok(None);
        };
        if cooldown.until.is_some_and(|until| until <= clock.now()) {
            hosts.remove(&host);
            return Ok(None);
        }
        Ok(Some(cooldown))
    }

    pub(super) fn remember(
        &self,
        url: &str,
        kind: HttpFailureKind,
        observed: Instant,
        delay: ServerDelay,
        deadline: Instant,
    ) -> Result<(), RetryRefusal> {
        let until = match delay {
            ServerDelay::None => return Ok(()),
            ServerDelay::Minimum(wait) => observed.checked_add(wait),
            ServerDelay::Unknown => None,
        };
        if let Some((host, _)) = super::super::host_port(url) {
            let mut hosts = self
                .hosts
                .try_lock_until(deadline)
                .ok_or(RetryRefusal::Deadline)?;
            let new = Cooldown { until, kind };
            // None means no usable reset time: do not guess one. Overlapping
            // responses may extend a known restriction but never shorten it.
            hosts
                .entry(host)
                .and_modify(|old| {
                    let later = old.until.zip(until).is_some_and(|(old, new)| new > old);
                    if gripsack_kernel::cooldown::replace(
                        old.until.is_some(),
                        until.is_some(),
                        later,
                    ) {
                        *old = new;
                    }
                })
                .or_insert(new);
        }
        Ok(())
    }
}
