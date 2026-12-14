//! The attacks of the security review, each one a test: a pricing changed between `price` and
//! `reserve_discounts`, a reservation kept past its discount's end, one order reserving two
//! pricings at once, codes and customers the database would match or refuse on its own terms, and
//! the races that must hold, on three servers sharing one database.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{Cluster, cluster, error, order, orders};
use laravel::db::{self, col, values};
use laravel::time::{Timestamp, ToSpan};
use laravel_discount::prelude::*;
use laravel_discount::testing::{assert_uses, basket, expire};

/// $38.00: 2 shirts at $19.00.
fn shirt() -> Basket {
    basket([("TSHIRT", 2, "19.00")])
}

async fn code_uses(id: i64) -> i64 {
    db::table("discount_codes")
        .filter(col("id").eq(id))
        .value::<i64>("uses")
        .await
        .unwrap()
        .unwrap()
}

/// The redemptions of each order reserved or committed now.
async fn live(orders: &[common::Order]) -> Vec<u64> {
    let mut live = Vec::with_capacity(orders.len());
    for order in orders {
        let count = order
            .redemptions()
            .filter(
                Redemption::status.is_in([RedemptionStatus::Reserved, RedemptionStatus::Committed]),
            )
            .count()
            .await
            .unwrap();
        live.push(count);
    }
    live
}

#[tokio::test]
async fn a_pricing_claims_only_its_own_discounts_code() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            Discount::code("SUMMER10").percent(10).await.unwrap();
            let influencers = Discount::bulk("Influencers", 1).percent(15).await.unwrap();
            let single = influencers.codes().first().await.unwrap().unwrap();

            // Another discount's single-use code: its use isn't SUMMER10's to take.
            let mut summer = Discount::price(shirt().code("summer10")).await.unwrap();
            summer.applied[0].code_id = Some(single.id);
            let refused = order().await.reserve_discounts(&summer).await.unwrap_err();
            assert_eq!(
                error(&refused),
                Error::CodeNotFound {
                    code: "SUMMER10".into()
                }
            );
            assert_eq!(code_uses(single.id).await, 0);

            // A code's discount reserved without its code would skip the code's limit.
            let honest = Discount::price(shirt().code(single.code.as_str()))
                .await
                .unwrap();
            let mut codeless = honest.clone();
            codeless.applied[0].code_id = None;
            let refused = order()
                .await
                .reserve_discounts(&codeless)
                .await
                .unwrap_err();
            assert_eq!(
                error(&refused),
                Error::CodeNotFound {
                    code: single.code.clone()
                }
            );
            assert_uses(&influencers, 0).await;

            order().await.reserve_discounts(&honest).await.unwrap();
            let refused = order().await.reserve_discounts(&honest).await.unwrap_err();
            assert_eq!(error(&refused), Error::UsedUp { code: single.code });
        })
        .await;
}

#[tokio::test]
async fn reserving_again_after_the_discount_ended_keeps_the_reservation_as_it_was() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let summer = Discount::code("SUMMER10").percent(10).await.unwrap();
            let order = order().await;
            let pricing = Discount::price(shirt().code("summer10")).await.unwrap();
            let held = order.reserve_discounts(&pricing).await.unwrap().remove(0);

            db::table("discounts")
                .filter(col("id").eq(summer.id))
                .update(values! { ends_at: Timestamp::now() - 1.minute() })
                .await
                .unwrap();
            let refused = order.reserve_discounts(&pricing).await.unwrap_err();
            assert_eq!(
                error(&refused),
                Error::Expired {
                    code: "SUMMER10".into()
                }
            );
            let kept = order.redemptions().first().await.unwrap().unwrap();
            assert_eq!(
                (kept.id, kept.status, kept.expires_at),
                (held.id, RedemptionStatus::Reserved, held.expires_at),
                "its time isn't extended"
            );
            assert_uses(&summer, 1).await;

            // Its time isn't up, so it's still the order's: it commits.
            assert_eq!(order.commit_discounts().await.unwrap().len(), 1);
        })
        .await;
}

/// Two non-combining pricings of one order, reserved at once on three servers, as a customer's
/// two tabs checking out with different codes would: the order holds one of them.
#[tokio::test]
async fn one_order_reserving_two_pricings_at_once_holds_one() {
    let cluster = cluster(3).await;
    let (summer, winter, pricings, waiting) = cluster
        .on(0, async || {
            let summer = Discount::code("SUMMER10").percent(10).await.unwrap();
            let winter = Discount::code("WINTER20").percent(20).await.unwrap();
            let summer_pricing = Discount::price(shirt().code("summer10")).await.unwrap();
            let winter_pricing = Discount::price(shirt().code("winter20")).await.unwrap();
            (
                summer,
                winter,
                [summer_pricing, winter_pricing],
                orders(12).await,
            )
        })
        .await;

    let results = race_pairs(&cluster, &waiting, &pricings).await;
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    cluster
        .on(1, async || {
            let live = live(&waiting).await;
            assert!(
                live.iter().all(|&n| n == 1),
                "each order holds one: {live:?}"
            );
            let uses = Discount::query()
                .filter(Discount::id.is_in([summer.id, winter.id]))
                .pluck(Discount::uses)
                .await
                .unwrap();
            assert_eq!(uses.iter().sum::<i64>(), 12, "a use per order");
        })
        .await;
}

/// Each order of `orders` reserving both `pricings` at once, spread over the cluster.
async fn race_pairs(
    cluster: &Cluster,
    orders: &[common::Order],
    pricings: &[Pricing; 2],
) -> Vec<Result<usize, Error>> {
    cluster
        .race(orders.len() * 2, |i| {
            let (order, pricing) = (orders[i / 2].clone(), pricings[i % 2].clone());
            Box::pin(async move {
                order
                    .reserve_discounts(&pricing)
                    .await
                    .map(|held| held.len())
                    .map_err(|e| error(&e))
            })
        })
        .await
}

#[tokio::test]
async fn a_code_is_only_itself_whatever_the_databases_collation() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let summer = Discount::code("SUMMER10").percent(10).await.unwrap();

            // MySQL's collation matches accents and case alike: SÚMMER10 would be SUMMER10.
            let accented = Discount::price(shirt().code("SÚMMER10")).await.unwrap();
            assert!(accented.applied.is_empty());
            assert_eq!(
                accented.rejected[0].error,
                Error::CodeNotFound {
                    code: "SÚMMER10".into()
                }
            );
            assert!(Discount::find_by_code("sümmer10").await.unwrap().is_none());

            // The case and the spaces around it are the same code, and count once.
            let variants =
                Discount::price(shirt().code("summer10").code(" SUMMER10 ").code("Summer10"))
                    .await
                    .unwrap();
            assert_eq!(variants.applied.len(), 1);
            assert!(variants.rejected.is_empty(), "{:?}", variants.rejected);
            let found = Discount::find_by_code(" summer10 ").await.unwrap();
            assert_eq!(found.map(|found| found.id), Some(summer.id));
        })
        .await;
}

#[tokio::test]
async fn a_basket_of_many_codes_is_priced_in_a_few_queries() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            Discount::code("SUMMER10").percent(10).await.unwrap();
            let mut many = shirt();
            for i in 0..5_000 {
                many = many.code(format!("GUESS{i}"));
            }
            let many = many.code("summer10");
            let queries = Arc::new(AtomicUsize::new(0));
            let counted = queries.clone();
            db::listen(move |_| {
                counted.fetch_add(1, Ordering::Relaxed);
            });
            let pricing = Discount::price(many).await.unwrap();
            assert_eq!(pricing.applied.len(), 1);
            assert_eq!(pricing.rejected.len(), 5_000);
            assert_eq!(pricing.rejected[0].code, "GUESS0", "in the basket's order");
            let queries = queries.load(Ordering::Relaxed);
            assert!(queries < 30, "{queries} queries");
        })
        .await;
}

#[tokio::test]
async fn a_discount_deleted_since_pricing_is_refused_as_gone() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let summer = Discount::code("SUMMER10").percent(10).await.unwrap();
            let code = Discount::price(shirt().code("summer10")).await.unwrap();
            summer.delete().await.unwrap();
            let sale = Discount::automatic("Winter sale")
                .percent(20)
                .await
                .unwrap();
            let automatic = Discount::price(shirt()).await.unwrap();
            sale.delete().await.unwrap();

            let refused = order().await.reserve_discounts(&code).await.unwrap_err();
            assert_eq!(
                error(&refused),
                Error::CodeNotFound {
                    code: "SUMMER10".into()
                }
            );
            let refused = order()
                .await
                .reserve_discounts(&automatic)
                .await
                .unwrap_err();
            assert_eq!(
                error(&refused),
                Error::Expired {
                    code: "Winter sale".into()
                }
            );
        })
        .await;
}

/// A guess at next week's code learns nothing: before it starts it doesn't exist.
#[tokio::test]
async fn a_code_that_hasnt_started_is_one_that_doesnt_exist() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let summer = Discount::code("SUMMER10").percent(10).await.unwrap();
            let pricing = Discount::price(shirt().code("summer10")).await.unwrap();
            db::table("discounts")
                .filter(col("id").eq(summer.id))
                .update(values! { starts_at: Timestamp::now() + 168.hours() })
                .await
                .unwrap();
            let not_found = Error::CodeNotFound {
                code: "SUMMER10".into(),
            };

            let early = Discount::price(shirt().code("summer10")).await.unwrap();
            assert_eq!(early.rejected[0].error, not_found);
            let refused = order().await.reserve_discounts(&pricing).await.unwrap_err();
            assert_eq!(error(&refused), not_found);
            assert_uses(&summer, 0).await;
        })
        .await;
}

#[tokio::test]
async fn a_customer_the_database_cant_keep_is_refused_at_pricing() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let summer = Discount::code("SUMMER10")
                .percent(10)
                .once_per_customer()
                .await
                .unwrap();
            // 255 characters of two bytes each fit every database's column.
            let longest = "é".repeat(255);
            let pricing = Discount::price(shirt().customer(&longest).code("summer10"))
                .await
                .unwrap();
            order().await.reserve_discounts(&pricing).await.unwrap();
            assert_uses(&summer, 1).await;

            let refused = Discount::price(shirt().customer(format!("{longest}é")))
                .await
                .unwrap_err();
            assert!(
                matches!(error(&refused), Error::Invalid { .. }),
                "{refused}"
            );
        })
        .await;
}

#[tokio::test]
async fn three_servers_reserving_one_order_at_once_hold_one_use() {
    let cluster = cluster(3).await;
    let (summer, order, pricing) = cluster
        .on(0, async || {
            let summer = Discount::code("SUMMER10")
                .percent(10)
                .once_per_customer()
                .await
                .unwrap();
            let pricing = Discount::price(shirt().customer("ada").code("summer10"))
                .await
                .unwrap();
            (summer, order().await, pricing)
        })
        .await;

    let held = cluster
        .race(9, |_| {
            let (order, pricing) = (order.clone(), pricing.clone());
            Box::pin(async move { order.reserve_discounts(&pricing).await.map(|r| r[0].id) })
        })
        .await;
    let ids: Vec<i64> = held.into_iter().map(Result::unwrap).collect();
    assert!(
        ids.iter().all(|&id| id == ids[0]),
        "one redemption: {ids:?}"
    );
    cluster
        .on(1, async || {
            assert_uses(&summer, 1).await;
            assert_eq!(live(std::slice::from_ref(&order)).await, [1]);
        })
        .await;
}

#[tokio::test]
async fn three_servers_releasing_one_order_at_once_give_its_use_back_once() {
    let cluster = cluster(3).await;
    let (summer, order) = cluster
        .on(0, async || {
            let summer = Discount::code("SUMMER10")
                .percent(10)
                .max_uses(1)
                .await
                .unwrap();
            let pricing = Discount::price(shirt().code("summer10")).await.unwrap();
            let order = order().await;
            order.reserve_discounts(&pricing).await.unwrap();
            order.commit_discounts().await.unwrap();
            (summer, order)
        })
        .await;

    let released = cluster
        .race(9, |_| {
            let order = order.clone();
            Box::pin(async move { order.release_discounts().await.unwrap().len() })
        })
        .await;
    assert_eq!(released.iter().sum::<usize>(), 1, "{released:?}");
    cluster
        .on(1, async || {
            assert_uses(&summer, 0).await;
            let refused = order.commit_discounts().await.unwrap();
            assert!(refused.is_empty(), "a released order has nothing to commit");
        })
        .await;
}

#[tokio::test]
async fn a_commit_racing_the_sweep_past_its_time_gives_the_use_back_once() {
    let cluster = cluster(3).await;
    let (summer, held) = cluster
        .on(0, async || {
            let summer = Discount::code("SUMMER10").percent(10).await.unwrap();
            let pricing = Discount::price(shirt().code("summer10")).await.unwrap();
            let held = orders(6).await;
            for order in &held {
                order.reserve_discounts(&pricing).await.unwrap();
                expire(order).await;
            }
            (summer, held)
        })
        .await;

    // A commit the sweep beat has nothing left to commit; one that beat the sweep is refused.
    let commits = cluster
        .race(12, |i| {
            let held = held.clone();
            Box::pin(async move {
                if i % 2 == 0 {
                    Discount::sweep().await.map(drop).map_err(|e| error(&e))
                } else {
                    match held[i / 2].commit_discounts().await {
                        Ok(committed) => {
                            assert!(committed.is_empty(), "{committed:?}");
                            Ok(())
                        }
                        Err(e) => Err(error(&e)),
                    }
                }
            })
        })
        .await;
    let expired = Error::ReservationExpired {
        code: "SUMMER10".into(),
    };
    assert!(
        commits
            .iter()
            .all(|done| done.as_ref().err().is_none_or(|e| *e == expired)),
        "{commits:?}"
    );
    cluster
        .on(1, async || {
            Discount::sweep().await.unwrap();
            assert_uses(&summer, 0).await;
            assert_eq!(live(&held).await, [0; 6]);
            let released = db::table("discount_outbox")
                .filter(col("name").eq("DiscountReleased"))
                .count()
                .await
                .unwrap();
            assert_eq!(released, 6, "each expires once");
        })
        .await;
}
