//! Spec: docs/spec/store.md
//!
//! One attempt: a request and the redirects it leads to.

use super::super::Client;
use super::super::failure::safe_url;
use super::super::kind::HttpFailureKind;
use super::Asked;
use super::cooldown::{Cooldown, ServerDelay, delay_from_headers};
use gripsack_engine::fetch::mirrors::routed;
use std::ops::ControlFlow;
use std::time::Instant;

/// The most redirects one attempt follows.
const REDIRECT_LIMIT: u8 = 10;

/// What one attempt came to, redirects followed.
pub(super) enum Answer {
    /// A 2xx response, with the URL that gave it.
    Body(ureq::Response, Option<&'static str>),
    /// Any other status, 3xx that is no redirect included.
    Status(
        u16,
        ureq::Response,
        ServerDelay,
        Instant,
        Option<&'static str>,
    ),
    Cooldown(Cooldown, String),
    Transport(Box<ureq::Transport>),
    /// A redirect that is not followed: no or an unusable `Location`, a
    /// target that is not `https`, or too many of them.
    Redirect(HttpFailureKind, Option<String>),
}

fn timed_out(url: &str) -> Answer {
    Answer::Redirect(HttpFailureKind::Timeout, Some(safe_url(url)))
}

impl Client {
    /// One attempt: the request and the redirects it leads to. Each hop is
    /// a request of its own: its target is first routed by `asked.mirrors`,
    /// the rules the first URL went through (`mirror::route`, D-0081), and the
    /// token is then decided for the URL requested, so a redirect out of the
    /// token's prefix, or into a mirror, goes without it.
    // claim: NET-2
    pub(super) fn attempt(
        &self,
        asked: Asked<'_>,
        token: Option<usize>,
        deadline: Instant,
    ) -> Answer {
        let mut url = asked.url().to_owned();
        let mut hops = 0u8;
        loop {
            // The caller checks the original host before admitting an attempt;
            // a redirect is a fresh admission for its actual destination.
            if hops != 0
                && let Some(refused) = self.held_back(&url, deadline)
            {
                return refused;
            }
            let (response, variable) = match self.send(&url, asked, token, deadline) {
                ControlFlow::Continue(sent) => sent,
                ControlFlow::Break(answer) => return answer,
            };
            let status = response.status();
            let observed = self.now();
            let Some(delay) = self.note_delay(&url, &response, observed, deadline) else {
                return timed_out(&url);
            };
            if (200..300).contains(&status) {
                return Answer::Body(response, variable);
            }
            if !matches!(status, 301 | 302 | 303 | 307 | 308) {
                return Answer::Status(status, response, delay, observed, variable);
            }
            hops = hops.saturating_add(1);
            url = match self.redirect_target(&url, &response, asked, hops) {
                Ok(target) => target,
                Err(kind) => return Answer::Redirect(kind, Some(safe_url(&url))),
            };
        }
    }

    /// Why the redirect target `url` is not requested now.
    fn held_back(&self, url: &str, deadline: Instant) -> Option<Answer> {
        match self.cooldowns.active(url, deadline, self.clocks.monotonic) {
            Ok(Some(cooldown)) => Some(Answer::Cooldown(cooldown, safe_url(url))),
            Err(_) => Some(timed_out(url)),
            Ok(None) => None,
        }
    }

    /// One request: the response of any status, with the variable whose token
    /// it carried, or what the attempt came to without one.
    fn send(
        &self,
        url: &str,
        asked: Asked<'_>,
        token: Option<usize>,
        deadline: Instant,
    ) -> ControlFlow<Answer, (ureq::Response, Option<&'static str>)> {
        let remaining = deadline.saturating_duration_since(self.now());
        if remaining.is_zero() {
            return ControlFlow::Break(timed_out(url));
        }
        let Some(request) = self.request(url) else {
            return ControlFlow::Break(Answer::Redirect(
                HttpFailureKind::InvalidRequest,
                Some(safe_url(url)),
            ));
        };
        let mut request = request.set("User-Agent", "gripsack").timeout(remaining);
        if asked.bytes {
            request = request.set("Accept", "application/octet-stream");
        }
        let attached = self.policy.sent(url, token);
        let variable = attached.map(|token| token.variable);
        if let Some(token) = attached {
            request = request.set("Authorization", &token.header);
        }
        match request.call() {
            Ok(response) | Err(ureq::Error::Status(_, response)) => {
                ControlFlow::Continue((response, variable))
            }
            Err(ureq::Error::Transport(error)) => {
                ControlFlow::Break(Answer::Transport(Box::new(error)))
            }
        }
    }

    /// What the response says about waiting, remembered for its host. None
    /// when the deadline passed before it could be.
    fn note_delay(
        &self,
        url: &str,
        response: &ureq::Response,
        observed: Instant,
        deadline: Instant,
    ) -> Option<ServerDelay> {
        let status = response.status();
        let primary = response.header("x-ratelimit-remaining") == Some("0");
        let delay = if primary || status == 429 || response.header("retry-after").is_some() {
            delay_from_headers(response, primary, status == 429, self.clocks.wall.now())
        } else {
            ServerDelay::None
        };
        let kind = match status {
            403 | 429 => HttpFailureKind::RateLimited(status),
            _ => HttpFailureKind::HostCooldown,
        };
        self.cooldowns
            .remember(url, kind, observed, delay, deadline)
            .ok()
            .map(|()| delay)
    }

    /// Where the redirect of `response`, the `hops`th, leads.
    fn redirect_target(
        &self,
        url: &str,
        response: &ureq::Response,
        asked: Asked<'_>,
        hops: u8,
    ) -> Result<String, HttpFailureKind> {
        let target = response.header("location").and_then(|location| {
            url::Url::parse(url)
                .and_then(|base| base.join(location))
                .ok()
        });
        let Some(target) = target else {
            return Err(HttpFailureKind::InvalidResponse);
        };
        // Where the machine's rules send the target, as for the first
        // URL; the scheme is checked on what is requested.
        let target = routed(asked.mirrors, target.as_str());
        if self.https_only
            && !url::Url::parse(&target).is_ok_and(|target| target.scheme() == "https")
        {
            return Err(HttpFailureKind::NotHttps);
        }
        if hops > REDIRECT_LIMIT {
            return Err(HttpFailureKind::InvalidResponse);
        }
        Ok(target)
    }
}
