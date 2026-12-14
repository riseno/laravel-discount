use laravel::model::Model;

use crate::{Redemption, RedemptionStatus};

/// What a redemption belongs to: the model's table and key, the idempotency key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Source {
    pub(crate) kind: String,
    pub(crate) id: i64,
}

impl Source {
    /// The source that `model` is.
    pub(crate) fn of<M: Model<Key: SourceKey>>(model: &M) -> Self {
        Self {
            kind: M::META.table.to_owned(),
            id: M::META.key.get(model).to_i64(),
        }
    }
}

/// The key of a model that redeems discounts: the `u64` that `laravel new` generates, or an
/// `i64`. A redemption keeps it as an `i64`.
///
/// ```
/// use laravel_discount::SourceKey;
///
/// assert_eq!(42_u64.to_i64(), 42);
/// ```
pub trait SourceKey: Copy + Send + Sync + 'static + private::Sealed {
    /// The key as a redemption keeps it.
    fn to_i64(self) -> i64;
}

impl SourceKey for i64 {
    fn to_i64(self) -> i64 {
        self
    }
}

// A bijection, so a key past `i64::MAX`, which no database's sequence reaches, still names one
// model.
impl SourceKey for u64 {
    fn to_i64(self) -> i64 {
        self.cast_signed()
    }
}

mod private {
    pub trait Sealed {}
    impl Sealed for i64 {}
    impl Sealed for u64 {}
}

/// A model that redeems discounts, such as an order, as Cashier's `Billable` is. Its key is the
/// idempotency key: an order has at most one live redemption of each discount. Implement it with
/// an empty `impl`:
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
/// # async fn example(order: Order) -> laravel::Result<()> {
/// assert_eq!(order.redemptions().count().await?, 0);
/// # Ok(()) }
/// ```
pub trait RedeemsDiscounts: Model<Key: SourceKey> {
    /// Its redemptions that hold a use, `Reserved` or `Committed`: a query, so `.get()`,
    /// `.count()` and filters work on it. One whose time ran out since the last sweep is still
    /// `Reserved` here, and refuses to commit.
    ///
    /// ```no_run
    /// # async fn example(order: impl laravel_discount::RedeemsDiscounts) -> laravel::Result<()> {
    /// let used = order.redemptions().get().await?;
    /// # Ok(()) }
    /// ```
    fn redemptions(&self) -> laravel::db::Builder<Redemption> {
        let source = Source::of(self);
        Redemption::query().filter(
            Redemption::source_type.eq(source.kind)
                & Redemption::source_id.eq(source.id)
                & Redemption::status
                    .is_in([RedemptionStatus::Reserved, RedemptionStatus::Committed]),
        )
    }
}
