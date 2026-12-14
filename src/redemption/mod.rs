//! Redemption: an order reserves the discounts of its pricing at checkout, then commits them when
//! it's paid, or releases them. Each use is claimed with a conditional update in one transaction,
//! so a limit never overshoots, and the order is the idempotency key, so a retry never counts
//! twice.

pub(crate) mod clock;
pub(crate) mod config;
mod redeem;

pub use config::DiscountConfig;
pub use redeem::*;

#[cfg(test)]
pub(crate) mod tests;
