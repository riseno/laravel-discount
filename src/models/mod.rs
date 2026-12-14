//! The models: discounts, their codes and items, and redemptions.

mod builder;
pub(crate) mod code;
mod codes;
mod discount;
mod item;
mod redemption;
pub(crate) mod source;
mod values;

pub use builder::*;
pub use code::DiscountCode;
pub use discount::{Discount, DiscountClass, DiscountKind, DiscountMethod};
pub use item::{DiscountItem, Item, ItemMatch, ItemRole};
pub use redemption::{Redemption, RedemptionStatus, ReleaseReason};
pub use source::{RedeemsDiscounts, SourceKey};
pub use values::{OptionalMoney, Percent};
