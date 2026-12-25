//! When an email to Resend is worth sending again. Every attempt carries the
//! same idempotency key, so a retry after a reply that got lost can't send
//! the email twice.

use std::error::Error;
use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use log::warn;
use reqwest::StatusCode;

/// The waits between attempts: one more attempt than there are waits.
pub const WAITS: [Duration; 2] = [Duration::from_secs(5), Duration::from_secs(30)];

/// Why one attempt failed.
#[derive(Debug)]
pub enum Failure {
    Unanswered(reqwest::Error),
    Refused { status: StatusCode, body: String },
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // reqwest's own message says only that sending failed; what lies
            // under it is the useful part (DNS, a refused connection).
            Failure::Unanswered(error) => match error.source() {
                Some(source) => write!(f, "no answer from Resend: {error} ({source})"),
                None => write!(f, "no answer from Resend: {error}"),
            },
            Failure::Refused { status, body } => write!(f, "Resend API error {status}: {body}"),
        }
    }
}

impl Error for Failure {}

impl From<reqwest::Error> for Failure {
    fn from(error: reqwest::Error) -> Self {
        Failure::Unanswered(error)
    }
}

impl Failure {
    /// Whether it may succeed if tried again: no whole answer, a fault at
    /// Resend, or too many sent at once. A used-up daily or monthly quota is
    /// also a 429, and is not worth repeating.
    fn is_transient(&self) -> bool {
        match self {
            Failure::Unanswered(error) => !error.is_builder(),
            Failure::Refused { status, body } => match status.as_u16() {
                500.. => true,
                429 => !body.contains("_quota_exceeded"),
                409 => body.contains("concurrent_idempotent_requests"),
                _ => false,
            },
        }
    }
}

/// Calls `send` with this email's key until it works, fails for good, or
/// the waits run out.
pub fn with_retries(
    waits: &[Duration],
    send: impl Fn(&str) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let key = idempotency_key();
    for wait in waits {
        match send(&key) {
            Err(failure) if failure.is_transient() => {
                warn!(
                    "Email not sent ({failure}); trying again in {}s",
                    wait.as_secs()
                );
                std::thread::sleep(*wait);
            }
            outcome => return outcome,
        }
    }
    send(&key)
}

/// A key unique to this email: Resend keeps one for 24 hours.
fn idempotency_key() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("flint-{}-{nanos}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// How many times an email that always fails this way is sent.
    fn attempts(status: u16, body: &str) -> anyhow::Result<usize> {
        let status = StatusCode::from_u16(status)?;
        let count = Cell::new(0);
        let sent = with_retries(&[Duration::ZERO; 2], |_| {
            count.set(count.get() + 1);
            Err(Failure::Refused {
                status,
                body: body.to_string(),
            })
        });
        anyhow::ensure!(sent.is_err(), "it should have failed");
        Ok(count.get())
    }

    #[test]
    fn a_passing_problem_is_tried_three_times() -> anyhow::Result<()> {
        assert_eq!(attempts(502, "<html>")?, 3);
        assert_eq!(attempts(429, "rate_limit_exceeded")?, 3);
        assert_eq!(attempts(409, "concurrent_idempotent_requests")?, 3);
        Ok(())
    }

    #[test]
    fn a_refusal_is_not_tried_again() -> anyhow::Result<()> {
        assert_eq!(attempts(422, "validation_error")?, 1);
        assert_eq!(attempts(401, "invalid_api_key")?, 1);
        assert_eq!(attempts(429, "daily_quota_exceeded")?, 1);
        assert_eq!(attempts(409, "invalid_idempotent_request")?, 1);
        Ok(())
    }
}
