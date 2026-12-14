//! The whole flow on three servers sharing one database: a basket with codes is priced on one,
//! its orders race across all three for a code's last uses, and are committed, released, or left
//! to expire and swept on another. Each discount's uses are checked against its live redemptions
//! throughout, and against its `max_uses`.

mod common;

use common::{Cluster, Order, cluster, error, orders};
use laravel_discount::prelude::*;
use laravel_discount::testing::{basket, expire};

/// Check `discount`'s uses are its live redemptions, reserved or committed, and no more than its
/// `max_uses`, and return them.
async fn checked(discount: &Discount) -> i64 {
    let now = Discount::query()
        .filter(Discount::id.eq(discount.id))
        .first()
        .await
        .unwrap()
        .unwrap();
    let live = Redemption::query()
        .filter(
            Redemption::discount_id.eq(discount.id)
                & Redemption::status
                    .is_in([RedemptionStatus::Reserved, RedemptionStatus::Committed]),
        )
        .count()
        .await
        .unwrap();
    assert_eq!(
        u64::try_from(now.uses).unwrap(),
        live,
        "{}'s uses are its live redemptions",
        now.title
    );
    assert!(
        now.max_uses.is_none_or(|max| now.uses <= max),
        "{} went over",
        now.title
    );
    now.uses
}

/// The orders of `orders` that reserved `pricing`, all at once across the cluster; each refused
/// one is refused `refusal`.
async fn reserve(
    cluster: &Cluster,
    orders: Vec<Order>,
    pricing: &Pricing,
    refusal: &Error,
) -> Vec<Order> {
    let refused = cluster
        .race(orders.len(), |i| {
            let (order, pricing) = (orders[i].clone(), pricing.clone());
            Box::pin(async move {
                order
                    .reserve_discounts(&pricing)
                    .await
                    .err()
                    .map(|e| error(&e))
            })
        })
        .await;
    assert!(
        refused.iter().flatten().all(|e| e == refusal),
        "{refused:?}"
    );
    orders
        .into_iter()
        .zip(refused)
        .filter_map(|(order, refused)| refused.is_none().then_some(order))
        .collect()
}

#[tokio::test]
async fn a_basket_with_codes_goes_from_pricing_to_the_sweep_across_three_servers() {
    let cluster = cluster(3).await;
    let used_up = Error::UsedUp {
        code: "SUMMER10".into(),
    };
    let (summer, shipping, pricing, waiting) = cluster
        .on(0, async || {
            let summer = Discount::code("SUMMER10")
                .percent(10)
                .max_uses(6)
                .combines_with(DiscountClass::Shipping)
                .await
                .unwrap();
            let shipping = Discount::code("SHIPFREE")
                .free_shipping()
                .combines_with(DiscountClass::Order)
                .await
                .unwrap();
            let pricing = Discount::price(
                basket([("TSHIRT", 2, "19.00")])
                    .code("summer10")
                    .code("shipfree"),
            )
            .await
            .unwrap();
            assert_eq!(pricing.total, Money::of("34.20", "USD").unwrap());
            assert!(pricing.free_shipping && pricing.rejected.is_empty());
            (summer, shipping, pricing, orders(10).await)
        })
        .await;

    let reserved = reserve(&cluster, waiting, &pricing, &used_up).await;
    assert_eq!(reserved.len(), 6, "SUMMER10 has 6 uses");
    cluster
        .on(1, async || {
            assert_eq!(checked(&summer).await, 6);
            assert_eq!(checked(&shipping).await, 6, "a refused order holds neither");
        })
        .await;

    let [paid, cancelled, abandoned] = [0, 2, 4].map(|i| reserved[i..i + 2].to_vec());
    cluster
        .on(0, async || {
            for order in &paid {
                assert_eq!(order.commit_discounts().await.unwrap().len(), 2);
            }
        })
        .await;
    cluster
        .on(1, async || {
            for order in &cancelled {
                assert_eq!(order.release_discounts().await.unwrap().len(), 2);
            }
            for order in &abandoned {
                expire(order).await;
            }
        })
        .await;
    cluster
        .on(2, async || {
            assert_eq!(Discount::sweep().await.unwrap(), 4, "2 orders of 2 codes");
            assert_eq!(checked(&summer).await, 2);
            assert_eq!(checked(&shipping).await, 2);
        })
        .await;

    // The 4 uses given back go to 4 of 8 more orders, the cancelled ones among them.
    let again = [cancelled, cluster.on(2, async || orders(6).await).await].concat();
    let reserved = reserve(&cluster, again, &pricing, &used_up).await;
    assert_eq!(reserved.len(), 4);
    cluster
        .on(0, async || {
            for order in &reserved {
                order.commit_discounts().await.unwrap();
            }
            assert_eq!(checked(&summer).await, 6);
            assert_eq!(checked(&shipping).await, 6);
        })
        .await;
}

#[tokio::test]
async fn servers_reserving_committing_releasing_and_sweeping_at_once_never_go_over() {
    let cluster = cluster(3).await;
    let (summer, pricing, held, waiting) = cluster
        .on(0, async || {
            let summer = Discount::code("SUMMER10")
                .percent(10)
                .max_uses(5)
                .await
                .unwrap();
            let pricing = Discount::price(basket([("TSHIRT", 2, "19.00")]).code("summer10"))
                .await
                .unwrap();
            let held = orders(5).await;
            for order in &held {
                order.reserve_discounts(&pricing).await.unwrap();
            }
            for order in &held[2..] {
                expire(order).await;
            }
            (summer, pricing, held, orders(12).await)
        })
        .await;

    // One server commits the first order, one releases the second, one sweeps the 3 expired,
    // while 12 more orders reserve. PostgreSQL and MySQL skip a discount another server has
    // locked, so that sweep may leave the 3 to the next.
    let refused = cluster
        .race(15, |i| {
            let (held, waiting, pricing) = (held.clone(), waiting.clone(), pricing.clone());
            Box::pin(async move {
                let done = match i {
                    0 => held[0].commit_discounts().await.map(drop),
                    1 => held[1].release_discounts().await.map(drop),
                    2 => Discount::sweep().await.map(drop),
                    _ => waiting[i - 3].reserve_discounts(&pricing).await.map(drop),
                };
                done.err().map(|e| error(&e))
            })
        })
        .await;
    assert!(
        refused.iter().flatten().all(|e| *e
            == Error::UsedUp {
                code: "SUMMER10".into()
            }),
        "{refused:?}"
    );
    let reserved = refused.iter().filter(|e| e.is_none()).count() - 3;
    cluster
        .on(1, async || {
            Discount::sweep().await.unwrap();
            for order in &held[2..] {
                assert_eq!(order.redemptions().count().await.unwrap(), 0, "expired");
            }
            let uses = checked(&summer).await;
            assert_eq!(
                uses,
                1 + i64::try_from(reserved).unwrap(),
                "the commit, and each reserved"
            );
        })
        .await;
}
