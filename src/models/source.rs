use laravel::model::Model;

use crate::{PendingReservation, Pricing, Redemption, RedemptionStatus};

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

    /// All its redemptions, whatever their status.
    pub(crate) fn history(&self) -> laravel::db::Builder<Redemption> {
        Redemption::query().filter(
            Redemption::source_type.eq(self.kind.as_str()) & Redemption::source_id.eq(self.id),
        )
    }

    /// Its redemptions that hold a use, `Reserved` or `Committed`.
    pub(crate) fn redemptions(&self) -> laravel::db::Builder<Redemption> {
        self.history().filter(
            Redemption::status.is_in([RedemptionStatus::Reserved, RedemptionStatus::Committed]),
        )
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
        Source::of(self).redemptions()
    }

    /// Reserve the discounts `pricing` applied, a use of each, to keep while the order is paid:
    /// 15 minutes, or [`expires_in`](PendingReservation::expires_in). Reserving again *sets*
    /// what the order has: the same discount, code and customer keep their use and start the
    /// time again, one the pricing no longer has is released, even one that expired, and a new
    /// one is claimed. Awaits to the order's redemptions, in discount id order.
    ///
    /// Reserve the pricing the server computed, as `price` returned it, never one a client sent
    /// or one changed since: it trusts its amounts. One order's reserves, commits and releases
    /// run one at a time, so of two reserves at once, such as two tabs checking out, the last
    /// sets what the order has.
    ///
    /// ```no_run
    /// use laravel_discount::prelude::*;
    ///
    /// # async fn example(order: impl RedeemsDiscounts, pricing: Pricing) -> laravel::Result<()> {
    /// let redemptions = order.reserve_discounts(&pricing).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// Awaited, [`Error::UsedUp`](crate::Error::UsedUp) when a discount or its code has no use
    /// left, [`AlreadyUsed`](crate::Error::AlreadyUsed) when the customer has used theirs,
    /// [`CodeNotFound`](crate::Error::CodeNotFound) for a code that's gone or hasn't started,
    /// [`Expired`](crate::Error::Expired) for one that's ended and an automatic discount out of
    /// its window or gone, [`CustomerRequired`](crate::Error::CustomerRequired) for a discount of
    /// one use per customer and a basket with none, and
    /// [`NotInOrganization`](crate::Error::NotInOrganization) for another organization's: nothing
    /// was reserved. [`Invalid`](crate::Error::Invalid) for a time under a second or over 30
    /// days.
    fn reserve_discounts(&self, pricing: &Pricing) -> PendingReservation {
        PendingReservation::new(Source::of(self), pricing)
    }

    /// Commit the order's reservations, such as when it's paid, in one transaction: each one's
    /// use is kept for good. Returns its redemptions, `Committed`; one committed already is
    /// returned as it is, and none reserved, or all released, is `Ok(vec![])`.
    ///
    /// ```no_run
    /// # async fn example(order: impl laravel_discount::RedeemsDiscounts) -> laravel::Result<()> {
    /// let redeemed = order.commit_discounts().await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::ReservationExpired`](crate::Error::ReservationExpired) when one of them ran out of
    /// time, before or after the sweep, and none is committed: price and reserve again, then
    /// commit.
    fn commit_discounts(&self) -> impl Future<Output = laravel::Result<Vec<Redemption>>> + Send {
        Redemption::end_all(Source::of(self), RedemptionStatus::Committed)
    }

    /// Release the order's redemptions, reserved or committed, such as when it's cancelled or
    /// refunded, in one transaction: each one's use comes back, once. Returns them, `Released`;
    /// none is `Ok(vec![])`.
    ///
    /// ```no_run
    /// # async fn example(order: impl laravel_discount::RedeemsDiscounts) -> laravel::Result<()> {
    /// let released = order.release_discounts().await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// The database's, when it can't be reached.
    fn release_discounts(&self) -> impl Future<Output = laravel::Result<Vec<Redemption>>> + Send {
        Redemption::end_all(Source::of(self), RedemptionStatus::Released)
    }
}
