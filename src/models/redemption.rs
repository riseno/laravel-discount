use laravel::db::{self, col};
use laravel::model::model;
use laravel::prelude::*;
use laravel::time::Timestamp;
use laravel_currency::Money;
use serde::{Deserialize, Serialize};

use crate::RedeemsDiscounts;

/// Where a redemption stands. `Reserved` and `Committed` hold a use; it leaves them once, and
/// gives the use back then.
///
/// ```
/// use laravel_discount::RedemptionStatus;
///
/// assert_eq!(serde_json::to_value(RedemptionStatus::Committed).unwrap(), "committed");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RedemptionStatus {
    /// Held at checkout until it's committed, released, or its time runs out.
    Reserved,
    /// Used: the order was paid.
    Committed,
    /// Given back: the order was cancelled or refunded.
    Released,
    /// Given back when its time ran out before a commit.
    Expired,
}

/// Why a use came back, in [`DiscountReleased`](crate::DiscountReleased).
///
/// ```
/// use laravel_discount::ReleaseReason;
///
/// assert_eq!(serde_json::to_value(ReleaseReason::Expired).unwrap(), "expired");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReleaseReason {
    /// `release_discounts()`.
    Released,
    /// The sweep, for a reservation past its time.
    Expired,
}

/// One discount used by one order: a row of `discount_redemptions`. An order has at most one
/// `Reserved` or `Committed` redemption of a discount, so a retry never counts twice.
///
/// ```no_run
/// use laravel_discount::prelude::*;
///
/// # async fn example(order: impl RedeemsDiscounts) -> laravel::Result<()> {
/// for redemption in order.redemptions().get().await? {
///     println!("{:?}: {} off, {:?}", redemption.code, redemption.amount, redemption.status);
/// }
/// # Ok(()) }
/// ```
#[model(table = "discount_redemptions")]
#[non_exhaustive]
pub struct Redemption {
    pub id: i64,
    pub discount_id: i64,
    /// The code it was redeemed with, or `None` for an automatic discount.
    pub code_id: Option<i64>,
    pub code: Option<String>,
    /// The basket's customer, for per-customer limits.
    pub customer: Option<String>,
    /// The order's table, such as `orders`.
    pub source_type: String,
    /// The order's key: the idempotency key.
    pub source_id: i64,
    pub status: RedemptionStatus,
    /// What it took off, in the columns `amount_amount` and `amount_currency`.
    #[embed]
    pub amount: Money,
    /// When a `Reserved` one runs out, by the database's clock.
    pub expires_at: Timestamp,
    /// `{discount_id}:{source_type}:{source_id}` while it's `Reserved` or `Committed`, and
    /// `None` after, so an order has one live redemption of a discount.
    pub active_key: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Redemption {
    /// Its order, as an `M`, or `None` when it belongs to another model or the order is gone.
    ///
    /// ```no_run
    /// use laravel::model::model;
    /// use laravel_discount::prelude::*;
    ///
    /// #[model]
    /// pub struct Order {
    ///     pub id: u64,
    /// }
    ///
    /// impl RedeemsDiscounts for Order {}
    ///
    /// # async fn example(redemption: Redemption) -> laravel::Result<()> {
    /// if let Some(order) = redemption.source::<Order>().await? {
    ///     println!("redeemed by order {}", order.id);
    /// }
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// The database's, when it can't be read.
    pub async fn source<M: RedeemsDiscounts>(&self) -> laravel::Result<Option<M>> {
        if self.source_type != M::META.table {
            return Ok(None);
        }
        db::table(M::META.table)
            .filter(col(M::META.key.name()).eq(self.source_id))
            .first::<M>()
            .await
    }
}
