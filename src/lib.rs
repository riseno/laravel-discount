#![doc = include_str!("../README.md")]

mod console;
mod error;
mod events;
mod integrations;
mod models;
mod pricing;
mod redemption;
mod rules;
mod service_provider;
pub mod testing;

#[cfg(test)]
extern crate self as laravel_discount;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;

pub use error::{DiscountError, Error};
pub use events::{DiscountEvent, DiscountRedeemed, DiscountReleased, Inbox, Outbox};
pub use models::*;
pub use pricing::*;
pub use redemption::*;
#[allow(unused_imports, reason = "step 3 fills rules/")]
pub use rules::*;
pub use service_provider::DiscountServiceProvider;

/// What most code needs: `use laravel_discount::prelude::*;`, with laravel-currency's `Money`,
/// `Currency` and `Rounding`, and `ToSpan` for `30.minutes()`, beside the package's own.
pub mod prelude {
    pub use crate::{
        Basket, Discount, DiscountClass, DiscountCode, DiscountError, DiscountKind, DiscountMethod,
        DiscountServiceProvider, Error, Item, Line, Pricing, RedeemsDiscounts, Redemption,
        RedemptionStatus,
    };
    pub use laravel::time::ToSpan;
    pub use laravel_currency::{Currency, Money, Rounding};
}
