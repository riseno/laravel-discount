//! The domain events. Each is written to the outbox in the transaction that made the change, then
//! dispatched as a Laravel event, so a `#[listener]` hears it and `#[listener(queued)]` hands it to
//! the queue. Delivery is at least once: deduplicate on `id` with
//! [`Inbox::once`](crate::Inbox::once).

use laravel::event::Event;
use laravel::queue::Queueable;
use laravel_currency::Money;
use serde::{Deserialize, Serialize};

use crate::ReleaseReason;

pub(crate) mod outbox;

pub use outbox::{Inbox, Outbox};

/// A domain event's name and id, as the outbox stores it.
pub trait DiscountEvent: Serialize + Send + Sync + 'static {
    /// The name the outbox stores, which is the type's name.
    const NAME: &'static str;

    /// The event's id, a ULID, the same on every delivery.
    fn id(&self) -> &str;
}

macro_rules! events {
    ($($(#[$meta:meta])* $name:ident { $($(#[$field_meta:meta])* pub $field:ident: $ty:ty,)* })*) => {
        $(
            $(#[$meta])*
            #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Event, Queueable)]
            #[non_exhaustive]
            pub struct $name {
                /// The event's id, a ULID, the same on every delivery.
                pub id: String,
                $($(#[$field_meta])* pub $field: $ty,)*
            }

            impl DiscountEvent for $name {
                const NAME: &'static str = stringify!($name);

                fn id(&self) -> &str {
                    &self.id
                }
            }
        )*

        /// Dispatch an outbox row's event by its name.
        pub(crate) async fn dispatch(name: &str, payload: &str) -> laravel::Result<()> {
            match name {
                $(stringify!($name) => laravel::event::dispatch(serde_json::from_str::<$name>(payload)?).await,)*
                other => Err(laravel::Error::msg(format!("the outbox has an event it doesn't know: `{other}`"))),
            }
        }
    };
}

events! {
    /// An order's discount was used: its reservation was committed when the order was paid.
    ///
    /// ```no_run
    /// use laravel_discount::DiscountRedeemed;
    ///
    /// laravel::Application::configure().with_events(|events, _| {
    ///     events.listen(async |redeemed: laravel::event::Event<DiscountRedeemed>| {
    ///         tracing::info!(discount = redeemed.discount_id, amount = %redeemed.amount, "Discount redeemed");
    ///     });
    /// });
    /// ```
    DiscountRedeemed {
        pub redemption_id: i64,
        pub discount_id: i64,
        /// The code, or `None` for an automatic discount.
        pub code: Option<String>,
        pub customer: Option<String>,
        /// The order's table, such as `orders`.
        pub source_type: String,
        pub source_id: i64,
        /// What it took off.
        pub amount: Money,
    }

    /// An order's discount gave its use back: released, as for an order cancelled or refunded,
    /// or expired before a commit.
    ///
    /// ```no_run
    /// use laravel::event::listener;
    /// use laravel_discount::{DiscountReleased, Inbox};
    ///
    /// #[listener(queued)]
    /// async fn refund_report(released: laravel::event::Event<DiscountReleased>) -> laravel::Result<()> {
    ///     if released.redeemed {
    ///         Inbox::once("refund-report", &released.id, async || {
    ///             // Take released.amount off the month's discounts...
    ///             Ok(())
    ///         })
    ///         .await?;
    ///     }
    ///     Ok(())
    /// }
    /// ```
    DiscountReleased {
        pub redemption_id: i64,
        pub discount_id: i64,
        pub code: Option<String>,
        pub customer: Option<String>,
        pub source_type: String,
        pub source_id: i64,
        pub amount: Money,
        /// [`Released`](crate::ReleaseReason::Released) or [`Expired`](crate::ReleaseReason::Expired).
        pub reason: ReleaseReason,
        /// Whether it was committed first, so a [`DiscountRedeemed`] was recorded for it.
        pub redeemed: bool,
    }
}
