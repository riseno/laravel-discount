//! Helpers for the application's tests: a basket, an order whose reservations ran out, a discount
//! that ends or starts now, and checks of a discount's uses and an order's redemptions. They read
//! the database, so they hold under `event::fake()`, and they panic with what they found, as
//! assertions do.
//!
//! ```no_run
//! use laravel_discount::prelude::*;
//! use laravel_discount::testing;
//!
//! # async fn example(order: impl RedeemsDiscounts, pricing: Pricing, discount: Discount) -> laravel::Result<()> {
//! let basket = testing::basket([("TSHIRT", 2, "19.00")]);
//! order.reserve_discounts(&pricing).await?;
//! testing::assert_uses(&discount, 1).await;
//! testing::expire(&order).await;
//! assert_eq!(Discount::sweep().await?, 1);
//! testing::assert_uses(&discount, 0).await;
//! # Ok(()) }
//! ```

use laravel::db::{Raw, Values, values};
use laravel_currency::{Currency, Money};

use crate::redemption::clock;
use crate::{Basket, Discount, Line, RedeemsDiscounts, Redemption, RedemptionStatus};

/// A USD basket with no customer and no codes, with a line of each `(id, quantity, unit price)`,
/// or of each `(id, quantity, unit price, tags)`.
///
/// The lines of one call have one shape, so to tag one, give each its tags: as `vec![..]` when
/// their numbers differ, and `vec![]` for none.
///
/// ```
/// use laravel_discount::prelude::*;
/// use laravel_discount::testing;
///
/// let basket = testing::basket([("TSHIRT", 2, "19.00"), ("MUG", 1, "12.00")]);
/// assert_eq!(basket.lines[1].unit, Money::of("12.00", "USD")?);
///
/// let basket = testing::basket([("TEE", 2, "25.00", ["shirt"]), ("SOCKS", 1, "6.00", ["socks"])]);
/// assert_eq!(basket.lines[1].tags, ["socks"]);
///
/// let basket = testing::basket([
///     ("TEE", 2, "25.00", vec!["shirt", "summer"]),
///     ("MUG", 1, "12.00", vec![]),
/// ]);
/// assert!(basket.lines[1].tags.is_empty());
/// # Ok::<_, laravel_currency::Error>(())
/// ```
///
/// # Panics
///
/// When a price isn't a USD amount, such as `"19.999"`.
#[must_use]
pub fn basket(lines: impl IntoIterator<Item = impl BasketLine>) -> Basket {
    let usd = Currency::of("USD").expect("USD is a currency");
    lines.into_iter().fold(Basket::new(usd), |basket, line| {
        basket.line(line.into_line())
    })
}

/// A line [`basket`] takes: `(id, quantity, unit price)`, or `(id, quantity, unit price, tags)`.
/// The quantity is any integer type, as [`Line::new`] takes.
pub trait BasketLine {
    /// The USD line.
    fn into_line(self) -> Line;
}

impl<Q: TryInto<i64>> BasketLine for (&str, Q, &str) {
    fn into_line(self) -> Line {
        let (id, quantity, price) = self;
        (id, quantity, price, [""; 0]).into_line()
    }
}

impl<Q, T> BasketLine for (&str, Q, &str, T)
where
    Q: TryInto<i64>,
    T: IntoIterator,
    T::Item: Into<String>,
{
    fn into_line(self) -> Line {
        let (id, quantity, price, tags) = self;
        let unit = Money::of(price, "USD").unwrap_or_else(|e| {
            panic!("testing::basket: line {id:?}'s price {price:?} isn't USD: {e}")
        });
        Line::new(id, quantity, unit).tags(tags)
    }
}

/// Make the time of `order`'s reservations run out now, by the database's clock: they refuse
/// to commit, and [`Discount::sweep`] expires them.
///
/// ```no_run
/// # async fn example(order: impl laravel_discount::RedeemsDiscounts) {
/// laravel_discount::testing::expire(&order).await;
/// # }
/// ```
///
/// # Panics
///
/// When its redemptions can't be written.
pub async fn expire(order: &impl RedeemsDiscounts) {
    order
        .redemptions()
        .filter(Redemption::status.eq(RedemptionStatus::Reserved))
        .update_values(values! { expires_at: a_second_ago("testing::expire") })
        .await
        .unwrap_or_else(|e| panic!("testing::expire couldn't write the reservations: {e}"));
}

/// End `discount` now: its `ends_at` a second ago, by the database's clock, which
/// `app.travel(..)` doesn't move. Its codes are `Expired` at [`Discount::price`] and reserve, and
/// an automatic one no longer applies.
///
/// ```no_run
/// # async fn example(discount: laravel_discount::Discount) {
/// laravel_discount::testing::end(&discount).await;
/// # }
/// ```
///
/// # Panics
///
/// When its row can't be written.
pub async fn end(discount: &Discount) {
    let ended = values! { ends_at: a_second_ago("testing::end") };
    write(discount, "testing::end", ended).await;
}

/// Start `discount` now: its `starts_at` a second ago, by the database's clock, which
/// `app.travel(..)` doesn't move. Its codes are found, and an automatic one applies.
///
/// ```no_run
/// # async fn example(discount: laravel_discount::Discount) {
/// laravel_discount::testing::start(&discount).await;
/// # }
/// ```
///
/// # Panics
///
/// When its row can't be written.
pub async fn start(discount: &Discount) {
    let started = values! { starts_at: a_second_ago("testing::start") };
    write(discount, "testing::start", started).await;
}

/// The database's time a second ago, for `call`.
fn a_second_ago(call: &str) -> Raw {
    clock::later(-1).unwrap_or_else(|e| panic!("{call} has no database: {e}"))
}

/// Write `values` to `discount`'s row, for `call`.
async fn write(discount: &Discount, call: &str, values: Values) {
    Discount::query()
        .filter(Discount::id.eq(discount.id))
        .update_values(values)
        .await
        .unwrap_or_else(|e| panic!("{call} couldn't write discount {}: {e}", discount.id));
}

/// Check `discount` has `uses` uses held, reserved or committed, as its row says now.
///
/// ```no_run
/// # async fn example(discount: laravel_discount::Discount) {
/// laravel_discount::testing::assert_uses(&discount, 1).await;
/// # }
/// ```
///
/// # Panics
///
/// When it has another number, or is gone, or can't be read.
pub async fn assert_uses(discount: &Discount, uses: i64) {
    let now = Discount::query()
        .filter(Discount::id.eq(discount.id))
        .first()
        .await
        .unwrap_or_else(|e| panic!("discount {} can't be read: {e}", discount.id))
        .unwrap_or_else(|| panic!("discount {} is gone", discount.id));
    assert_eq!(
        now.uses, uses,
        "discount {} ({:?}) has {} uses, not {uses}",
        discount.id, discount.title, now.uses
    );
}

/// Check the codes `order` committed are `codes`, in any order and any case. An automatic
/// discount has no code, so check it with [`assert_uses`].
///
/// ```no_run
/// # async fn example(order: impl laravel_discount::RedeemsDiscounts) {
/// laravel_discount::testing::assert_redeemed(&order, &["SUMMER10"]).await;
/// # }
/// ```
///
/// # Panics
///
/// When it committed others, or its redemptions can't be read.
pub async fn assert_redeemed(order: &impl RedeemsDiscounts, codes: &[&str]) {
    let mut redeemed: Vec<String> = order
        .redemptions()
        .filter(Redemption::status.eq(RedemptionStatus::Committed))
        .pluck(Redemption::code)
        .await
        .unwrap_or_else(|e| panic!("the order's redemptions can't be read: {e}"))
        .into_iter()
        .flatten()
        .collect();
    let mut codes: Vec<String> = codes.iter().map(|code| code.to_uppercase()).collect();
    redeemed.sort();
    codes.sort();
    assert_eq!(
        redeemed, codes,
        "the order committed {redeemed:?}, not {codes:?}"
    );
}

#[cfg(test)]
mod tests {
    use laravel::time::{Timestamp, ToSpan};

    use super::*;
    use crate::Error;
    use crate::common::{cluster, error, order};

    #[tokio::test]
    async fn the_checks_read_what_reserve_commit_and_expire_did() {
        let cluster = cluster(1).await;
        cluster
            .on(0, async || {
                let summer = Discount::code("SUMMER10").percent(10).await.unwrap();
                let order = order().await;
                let basket = basket([("TSHIRT", 2, "19.00")]).code("summer10");
                let pricing = Discount::price(basket).await.unwrap();
                order.reserve_discounts(&pricing).await.unwrap();
                assert_uses(&summer, 1).await;
                assert_redeemed(&order, &[]).await;

                expire(&order).await;
                assert!(order.commit_discounts().await.is_err());
                assert_eq!(Discount::sweep().await.unwrap(), 1);
                assert_uses(&summer, 0).await;

                order.reserve_discounts(&pricing).await.unwrap();
                order.commit_discounts().await.unwrap();
                assert_redeemed(&order, &["summer10"]).await;
            })
            .await;
    }

    #[tokio::test]
    async fn a_discount_ends_and_starts_now_by_the_database_clock() {
        let cluster = cluster(1).await;
        cluster
            .on(0, async || {
                let month = Timestamp::now() + (30 * 24).hours();
                let shirts = || basket([("TSHIRT", 2, "19.00")]);
                let summer = Discount::code("SUMMER10")
                    .percent(10)
                    .ends_at(month)
                    .await
                    .unwrap();
                Discount::apply("summer10", shirts()).await.unwrap();
                end(&summer).await;
                let ended = Discount::apply("summer10", shirts()).await.unwrap_err();
                assert_eq!(
                    error(&ended),
                    Error::Expired {
                        code: "SUMMER10".into()
                    }
                );

                let sale = Discount::automatic("Winter sale")
                    .percent(20)
                    .starts_at(month)
                    .await
                    .unwrap();
                assert!(Discount::price(shirts()).await.unwrap().applied.is_empty());
                start(&sale).await;
                let pricing = Discount::price(shirts()).await.unwrap();
                assert_eq!(pricing.applied[0].title, "Winter sale");
            })
            .await;
    }

    #[tokio::test]
    #[should_panic(expected = "(\"Summer sale\") has 0 uses, not 1")]
    async fn a_failed_check_says_what_it_found() {
        let cluster = cluster(1).await;
        cluster
            .on(0, async || {
                let sale = Discount::automatic("Summer sale")
                    .percent(10)
                    .await
                    .unwrap();
                assert_uses(&sale, 1).await;
            })
            .await;
    }

    #[test]
    #[should_panic(expected = "line \"MUG\"'s price \"1.999\" isn't USD")]
    fn a_basket_refuses_a_price_it_cant_read() {
        let _ = basket([("MUG", 1, "1.999")]);
    }
}
