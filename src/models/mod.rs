//! The models: discounts, their codes and items, and redemptions.

mod builder;
mod code;
mod codes;
mod discount;
mod item;
mod redemption;
pub(crate) mod source;
mod values;

#[allow(unused_imports, reason = "step 2 fills it")]
pub use builder::*;
pub use code::DiscountCode;
#[allow(unused_imports, reason = "step 2 fills it")]
pub use codes::*;
pub use discount::{Discount, DiscountClass, DiscountKind, DiscountMethod};
pub use item::{DiscountItem, Item, ItemMatch, ItemRole};
pub use redemption::{Redemption, RedemptionStatus, ReleaseReason};
pub use source::{RedeemsDiscounts, SourceKey};
pub use values::{OptionalMoney, Percent};
