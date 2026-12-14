use laravel::config::Section;
use laravel::time::ExactDuration;

use crate::Error;

/// The longest a reservation lasts, in seconds: 30 days.
pub(crate) const LONGEST_RESERVATION: i64 = 30 * 24 * 60 * 60;

/// The package's settings, read from the environment when the application starts:
///
/// | Variable | Default | What it sets |
/// | --- | --- | --- |
/// | `DISCOUNT_RESERVE_MINUTES` | `15` | How long a reservation lasts when it doesn't say, from 1 minute to 30 days |
///
/// Or set them in code:
///
/// ```no_run
/// use laravel::Application;
/// use laravel::time::ToSpan;
/// use laravel_discount::DiscountConfig;
///
/// let app = Application::configure().with_config(|config, _| {
///     config.section_mut::<DiscountConfig>().reserve_for = 30.minutes().into();
/// });
/// # let _ = app;
/// ```
#[derive(Clone, Debug, Section)]
#[non_exhaustive]
pub struct DiscountConfig {
    /// How long a reservation lasts when it doesn't say, read in minutes from
    /// `DISCOUNT_RESERVE_MINUTES`.
    #[env("DISCOUNT_RESERVE_MINUTES", minutes, default = 15)]
    pub reserve_for: ExactDuration,
}

impl DiscountConfig {
    #[allow(dead_code, reason = "step 4 reserves with it")]
    pub(crate) fn current() -> Self {
        laravel::config().section::<Self>().clone()
    }

    /// The error that names the setting that's out of range, if any.
    pub(crate) fn check(&self) -> Result<(), Error> {
        if self.reserve_for.as_secs() < 60 {
            return Err(Error::config(
                "DISCOUNT_RESERVE_MINUTES",
                "is under a minute: give a reservation at least 1 minute, such as 15",
            ));
        }
        if self.reserve_for.as_secs() > LONGEST_RESERVATION.unsigned_abs() {
            return Err(Error::config(
                "DISCOUNT_RESERVE_MINUTES",
                "is over 30 days, the longest a reservation can keep a use: give 43200 minutes or fewer, such as 15",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use laravel::time::ToSpan;

    use super::*;

    #[test]
    fn a_reservation_lasts_from_a_minute_to_30_days() {
        let check = |minutes: i64| {
            DiscountConfig {
                reserve_for: minutes.minutes().into(),
            }
            .check()
        };
        assert!(check(0).is_err());
        assert!(check(1).is_ok());
        assert!(check(30 * 24 * 60).is_ok());
        assert!(
            check(30 * 24 * 60 + 1)
                .unwrap_err()
                .to_string()
                .contains("30 days")
        );
    }
}
