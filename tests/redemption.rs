//! Redemption through the public API: reserving what `Discount::price` gave, committing,
//! releasing, the refusals a limit or a window changed since pricing gives, the sweep with its
//! command and schedule, and orders racing for the last uses on three servers.

mod common;

use common::{Cluster, Order, cluster, error, events, order, orders, usd};
use laravel::db::{self, col, values};
use laravel::testing::prelude::*;
use laravel::time::{ExactDuration, Timestamp};
use laravel_discount::prelude::*;
use laravel_discount::testing::{self, assert_uses, basket, expire};
use laravel_discount::{DiscountRedeemed, DiscountReleased, ReleaseReason};

/// $38.00: 2 shirts at $19.00.
fn shirt() -> Basket {
    basket([("TSHIRT", 2, "19.00")])
}

fn discounts(id: i64) -> db::Builder {
    db::table("discounts").filter(col("id").eq(id))
}

async fn customer_uses(discount: &Discount, customer: &str) -> i64 {
    db::table("discount_customer_uses")
        .filter(col("discount_id").eq(discount.id))
        .filter(col("customer").eq(customer))
        .pluck::<i64>("uses")
        .await
        .unwrap()[0]
}

/// The refusal of each of `orders` reserving `pricing`, all at once across the cluster.
async fn race(cluster: &Cluster, orders: &[Order], pricing: &Pricing) -> Vec<Option<Error>> {
    cluster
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
        .await
}

#[tokio::test]
async fn a_reservation_refuses_a_customer_its_column_would_cut() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            Discount::code("SUMMER10").percent(10).await.unwrap();
            let mut pricing = Discount::price(shirt().customer("ada").code("summer10"))
                .await
                .unwrap();
            pricing.customer = Some("a".repeat(256));
            let refused = order().await.reserve_discounts(&pricing).await.unwrap_err();
            assert!(
                matches!(error(&refused), Error::Invalid { .. }),
                "{refused}"
            );
            let counted = db::table("discount_customer_uses").count().await.unwrap();
            assert_eq!(counted, 0, "no row for a customer that would be cut");
        })
        .await;
}

#[tokio::test]
async fn a_reservation_is_committed_then_released_with_its_events() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let summer = Discount::code("SUMMER10").percent(10).await.unwrap();
            let order = order().await;
            let pricing = Discount::price(shirt().customer("ada").code("summer10"))
                .await
                .unwrap();

            let reserved = order.reserve_discounts(&pricing).await.unwrap();
            assert_eq!(reserved.len(), 1);
            let redemption = &reserved[0];
            assert_eq!(redemption.status, RedemptionStatus::Reserved);
            assert_eq!(
                (redemption.code.as_deref(), redemption.customer.as_deref()),
                (Some("SUMMER10"), Some("ada"))
            );
            assert_eq!(redemption.amount, usd("3.80"));
            assert_uses(&summer, 1).await;
            assert_eq!(customer_uses(&summer, "ada").await, 1);

            let committed = order.commit_discounts().await.unwrap();
            assert_eq!(committed[0].status, RedemptionStatus::Committed);
            let redeemed = events::<DiscountRedeemed>("DiscountRedeemed").await;
            let source = ("orders", order.id.cast_signed());
            assert_eq!(
                redeemed
                    .iter()
                    .map(|e| (
                        (e.redemption_id, e.discount_id, e.amount),
                        (e.code.as_deref(), e.customer.as_deref()),
                        (e.source_type.as_str(), e.source_id),
                    ))
                    .collect::<Vec<_>>(),
                [(
                    (redemption.id, summer.id, usd("3.80")),
                    (Some("SUMMER10"), Some("ada")),
                    source,
                )]
            );
            assert_eq!(
                order.commit_discounts().await.unwrap()[0].id,
                redemption.id,
                "a retried commit is Ok"
            );
            assert_eq!(
                events::<DiscountRedeemed>("DiscountRedeemed").await.len(),
                1
            );
            testing::assert_redeemed(&order, &["summer10"]).await;

            let released = order.release_discounts().await.unwrap();
            assert_eq!(released[0].status, RedemptionStatus::Released);
            assert_eq!(released[0].active_key, None);
            assert_uses(&summer, 0).await;
            assert_eq!(customer_uses(&summer, "ada").await, 0);
            let code = DiscountCode::query()
                .filter(DiscountCode::discount_id.eq(summer.id))
                .first()
                .await
                .unwrap()
                .unwrap();
            assert_eq!(code.uses, 0);
            let ended = events::<DiscountReleased>("DiscountReleased").await;
            assert_eq!(
                ended
                    .iter()
                    .map(|e| (
                        (e.redemption_id, e.discount_id, e.amount),
                        (e.code.as_deref(), e.customer.as_deref()),
                        (e.source_type.as_str(), e.source_id),
                        (e.reason, e.redeemed),
                    ))
                    .collect::<Vec<_>>(),
                [(
                    (redemption.id, summer.id, usd("3.80")),
                    (Some("SUMMER10"), Some("ada")),
                    source,
                    (ReleaseReason::Released, true),
                )]
            );

            assert!(order.release_discounts().await.unwrap().is_empty());
            assert_eq!(
                events::<DiscountReleased>("DiscountReleased").await.len(),
                1
            );
            assert_uses(&summer, 0).await;
        })
        .await;
}

#[tokio::test]
async fn reserving_again_sets_what_the_order_holds() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let summer = Discount::code("SUMMER10")
                .percent(10)
                .combines_with(DiscountClass::Order)
                .await
                .unwrap();
            let sale = Discount::automatic("Winter sale")
                .percent(10)
                .min_quantity(3)
                .combines_with(DiscountClass::Order)
                .await
                .unwrap();
            let order = order().await;
            let both = Discount::price(
                basket([("TSHIRT", 3, "19.00")])
                    .customer("ada")
                    .code("summer10"),
            )
            .await
            .unwrap();
            assert_eq!(both.applied.len(), 2);

            let first = order.reserve_discounts(&both).await.unwrap();
            let again = order.reserve_discounts(&both).await.unwrap();
            assert_eq!(
                first.iter().map(|r| r.id).collect::<Vec<_>>(),
                again.iter().map(|r| r.id).collect::<Vec<_>>(),
                "the same pricing keeps its redemptions"
            );
            assert_uses(&summer, 1).await;
            assert_uses(&sale, 1).await;

            let bob = Discount::price(shirt().customer("bob").code("summer10"))
                .await
                .unwrap();
            assert_eq!(bob.applied.len(), 1, "2 shirts aren't the sale's 3");
            let now = order.reserve_discounts(&bob).await.unwrap();
            assert_eq!(now.len(), 1);
            let ada = first.iter().find(|r| r.code.is_some()).unwrap();
            assert_ne!(now[0].id, ada.id, "another customer claims anew");
            assert_eq!(now[0].customer.as_deref(), Some("bob"));
            assert_uses(&summer, 1).await;
            assert_uses(&sale, 0).await;
            assert_eq!(customer_uses(&summer, "ada").await, 0);
            assert_eq!(customer_uses(&summer, "bob").await, 1);
            let released = events::<DiscountReleased>("DiscountReleased").await;
            assert_eq!(released.len(), 2);
            assert!(
                released
                    .iter()
                    .all(|r| r.reason == ReleaseReason::Released && !r.redeemed)
            );

            order.commit_discounts().await.unwrap();
            let kept = order.reserve_discounts(&bob).await.unwrap();
            assert_eq!(
                (kept[0].id, kept[0].status),
                (now[0].id, RedemptionStatus::Committed),
                "a committed one stays as it is"
            );
            assert_uses(&summer, 1).await;
        })
        .await;
}

#[tokio::test]
async fn a_limit_reached_since_pricing_rolls_back_the_others() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let sale = Discount::automatic("Winter sale")
                .percent(10)
                .combines_with(DiscountClass::Order)
                .await
                .unwrap();
            let summer = Discount::code("SUMMER10")
                .percent(10)
                .combines_with(DiscountClass::Order)
                .await
                .unwrap();
            let price =
                async |basket: Basket| Discount::price(basket.code("summer10")).await.unwrap();
            let ada = price(shirt().customer("ada")).await;
            let bob = price(shirt().customer("bob")).await;
            let guest = price(shirt()).await;
            assert_eq!(ada.applied.len(), 2, "the sale goes first, then the code");
            discounts(summer.id)
                .update(values! { max_uses: 2, max_uses_per_customer: 1 })
                .await
                .unwrap();
            order().await.reserve_discounts(&ada).await.unwrap();

            let order = order().await;
            let refused = order.reserve_discounts(&ada).await.unwrap_err();
            assert_eq!(
                error(&refused),
                Error::AlreadyUsed {
                    code: "SUMMER10".into()
                }
            );

            discounts(summer.id)
                .update(values! { max_uses: 1 })
                .await
                .unwrap();
            let refused = order.reserve_discounts(&bob).await.unwrap_err();
            assert_eq!(
                error(&refused),
                Error::UsedUp {
                    code: "SUMMER10".into()
                }
            );
            assert_uses(&sale, 1).await;
            assert_uses(&summer, 1).await;
            assert_eq!(order.redemptions().count().await.unwrap(), 0);

            discounts(summer.id)
                .update(values! { max_uses: None::<i64> })
                .await
                .unwrap();
            let refused = order.reserve_discounts(&guest).await.unwrap_err();
            assert_eq!(
                error(&refused),
                Error::CustomerRequired {
                    code: "SUMMER10".into()
                }
            );
        })
        .await;
}

#[tokio::test]
async fn a_discount_out_of_its_window_since_pricing_is_refused() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let sale = Discount::automatic("Winter sale")
                .percent(10)
                .await
                .unwrap();
            let order = order().await;
            let pricing = Discount::price(shirt()).await.unwrap();

            discounts(sale.id)
                .update(values! { ends_at: Timestamp::now() - 1.hour() })
                .await
                .unwrap();
            let refused = order.reserve_discounts(&pricing).await.unwrap_err();
            assert_eq!(
                error(&refused),
                Error::Expired {
                    code: "Winter sale".into()
                }
            );

            discounts(sale.id)
                .update(
                    values! { starts_at: Timestamp::now() + 1.hour(), ends_at: None::<Timestamp> },
                )
                .await
                .unwrap();
            let refused = order.reserve_discounts(&pricing).await.unwrap_err();
            assert_eq!(
                error(&refused),
                Error::Expired {
                    code: "Winter sale".into()
                }
            );
            assert_uses(&sale, 0).await;
        })
        .await;
}

#[tokio::test]
async fn a_disabled_discount_is_refused_until_its_enabled() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let mut summer = Discount::code("SUMMER10").percent(10).await.unwrap();
            let not_found = Error::CodeNotFound {
                code: "SUMMER10".into(),
            };
            let (early, late) = (order().await, order().await);
            let pricing = Discount::price(shirt().code("summer10")).await.unwrap();
            early.reserve_discounts(&pricing).await.unwrap();

            summer.disable().await.unwrap();
            let refused = Discount::price(shirt().code("summer10")).await.unwrap();
            assert_eq!(
                (refused.applied.len(), &refused.rejected[0].error),
                (0, &not_found)
            );
            let applied = Discount::apply("summer10", shirt()).await.unwrap_err();
            assert_eq!(error(&applied), not_found);
            let reserved = late.reserve_discounts(&pricing).await.unwrap_err();
            assert_eq!(error(&reserved), not_found);
            early.commit_discounts().await.unwrap();
            assert_uses(&summer, 1).await;

            summer.enable().await.unwrap();
            late.reserve_discounts(&pricing).await.unwrap();
            assert_uses(&summer, 2).await;

            let mut sale = Discount::automatic("Winter sale")
                .percent(10)
                .disabled()
                .await
                .unwrap();
            assert!(Discount::price(shirt()).await.unwrap().applied.is_empty());
            sale.enable().await.unwrap();
            let pricing = Discount::price(shirt()).await.unwrap();
            assert_eq!(pricing.applied[0].title, "Winter sale");
            sale.disable().await.unwrap();
            let refused = order().await.reserve_discounts(&pricing).await.unwrap_err();
            assert_eq!(
                error(&refused),
                Error::Expired {
                    code: "Winter sale".into()
                }
            );
            assert_uses(&sale, 0).await;
        })
        .await;
}

#[tokio::test]
async fn a_reservation_past_its_time_refuses_commit_and_is_swept_once() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let summer = Discount::code("SUMMER10").percent(10).await.unwrap();
            let order = order().await;
            let pricing = Discount::price(shirt().code("summer10")).await.unwrap();
            order.reserve_discounts(&pricing).await.unwrap();
            expire(&order).await;

            let refused = order.commit_discounts().await.unwrap_err();
            assert_eq!(
                error(&refused),
                Error::ReservationExpired {
                    code: "SUMMER10".into()
                }
            );
            assert_uses(&summer, 1).await;

            assert_eq!(Discount::sweep().await.unwrap(), 1);
            assert_eq!(Discount::sweep().await.unwrap(), 0);
            assert_uses(&summer, 0).await;
            let expired = events::<DiscountReleased>("DiscountReleased").await;
            assert_eq!(expired.len(), 1);
            assert_eq!(
                (expired[0].reason, expired[0].redeemed),
                (ReleaseReason::Expired, false)
            );
        })
        .await;
}

#[tokio::test]
async fn a_reservation_the_sweep_gave_to_another_order_refuses_commit() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let summer = Discount::code("SUMMER10")
                .percent(10)
                .max_uses(1)
                .await
                .unwrap();
            let (late, other) = (order().await, order().await);
            let pricing = Discount::price(shirt().code("summer10")).await.unwrap();
            late.reserve_discounts(&pricing).await.unwrap();
            expire(&late).await;
            assert_eq!(Discount::sweep().await.unwrap(), 1);
            other.reserve_discounts(&pricing).await.unwrap();
            other.commit_discounts().await.unwrap();

            let expired = Error::ReservationExpired {
                code: "SUMMER10".into(),
            };
            let refused = late.commit_discounts().await.unwrap_err();
            assert_eq!(error(&refused), expired);
            let again = late.commit_discounts().await.unwrap_err();
            assert_eq!(error(&again), expired, "a retried commit is refused too");
            assert_uses(&summer, 1).await;
            testing::assert_redeemed(&late, &[]).await;
            assert_eq!(
                other.commit_discounts().await.unwrap().len(),
                1,
                "a retried commit of a committed order is Ok"
            );

            // Priced again, the code is used up: reserving that pricing lets the expired one go.
            let repriced = Discount::price(shirt().code("summer10")).await.unwrap();
            assert!(repriced.applied.is_empty());
            late.reserve_discounts(&repriced).await.unwrap();
            assert!(late.commit_discounts().await.unwrap().is_empty());
            assert_uses(&summer, 1).await;
            assert_eq!(
                events::<DiscountReleased>("DiscountReleased").await.len(),
                1,
                "its use came back once"
            );
        })
        .await;
}

#[tokio::test]
async fn a_swept_reservation_refuses_commit_after_another_was_released() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            Discount::code("SUMMER10")
                .percent(10)
                .combines_with(DiscountClass::Order)
                .await
                .unwrap();
            Discount::automatic("Winter sale")
                .percent(10)
                .min_quantity(3)
                .combines_with(DiscountClass::Order)
                .await
                .unwrap();
            let order = order().await;
            let both = Discount::price(basket([("TSHIRT", 3, "19.00")]).code("summer10"))
                .await
                .unwrap();
            assert_eq!(both.applied.len(), 2);
            order.reserve_discounts(&both).await.unwrap();
            let summer = Discount::price(shirt().code("summer10")).await.unwrap();
            order.reserve_discounts(&summer).await.unwrap();
            expire(&order).await;
            assert_eq!(Discount::sweep().await.unwrap(), 1);

            // The sale's released redemption is newer than SUMMER10's expired one.
            let refused = order.commit_discounts().await.unwrap_err();
            assert_eq!(
                error(&refused),
                Error::ReservationExpired {
                    code: "SUMMER10".into()
                }
            );
        })
        .await;
}

#[tokio::test]
async fn a_reservation_lasts_a_second_to_30_days() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let sale = Discount::automatic("Winter sale")
                .percent(10)
                .await
                .unwrap();
            let order = order().await;
            let pricing = Discount::price(shirt()).await.unwrap();
            for duration in [ExactDuration::from(500.milliseconds()), 31.days().into()] {
                let refused = order
                    .reserve_discounts(&pricing)
                    .expires_in(duration)
                    .await
                    .unwrap_err();
                assert!(matches!(error(&refused), Error::Invalid { .. }));
            }
            order
                .reserve_discounts(&pricing)
                .expires_in(30.days())
                .await
                .unwrap();
            assert_uses(&sale, 1).await;
        })
        .await;
}

#[tokio::test]
async fn twelve_requests_for_five_uses_get_five() {
    let cluster = cluster(3).await;
    let (sale, orders, pricing) = cluster
        .on(0, async || {
            let sale = Discount::automatic("Winter sale")
                .percent(10)
                .max_uses(5)
                .await
                .unwrap();
            let pricing = Discount::price(shirt()).await.unwrap();
            (sale, orders(12).await, pricing)
        })
        .await;

    let refused = race(&cluster, &orders, &pricing).await;
    assert_eq!(refused.iter().filter(|e| e.is_none()).count(), 5);
    assert!(refused.iter().flatten().all(|e| *e
        == Error::UsedUp {
            code: "Winter sale".into()
        }));
    cluster.on(1, async || assert_uses(&sale, 5).await).await;
}

#[tokio::test]
async fn twelve_requests_for_a_customers_one_use_get_one() {
    let cluster = cluster(3).await;
    let (summer, orders, pricing) = cluster
        .on(0, async || {
            let summer = Discount::code("SUMMER10")
                .percent(10)
                .once_per_customer()
                .await
                .unwrap();
            let pricing = Discount::price(shirt().customer("ada").code("summer10"))
                .await
                .unwrap();
            (summer, orders(12).await, pricing)
        })
        .await;

    let refused = race(&cluster, &orders, &pricing).await;
    assert_eq!(refused.iter().filter(|e| e.is_none()).count(), 1);
    assert!(refused.iter().flatten().all(|e| *e
        == Error::AlreadyUsed {
            code: "SUMMER10".into()
        }));
    cluster.on(1, async || assert_uses(&summer, 1).await).await;
}

#[tokio::test]
async fn twelve_requests_for_a_bulk_codes_one_use_get_one() {
    let cluster = cluster(3).await;
    let (influencers, code, orders, pricing) = cluster
        .on(0, async || {
            let influencers = Discount::bulk("Influencers", 1)
                .prefix("INF-")
                .percent(10)
                .await
                .unwrap();
            let code = DiscountCode::query()
                .filter(DiscountCode::discount_id.eq(influencers.id))
                .first()
                .await
                .unwrap()
                .unwrap()
                .code;
            let pricing = Discount::price(shirt().code(code.as_str())).await.unwrap();
            (influencers, code, orders(12).await, pricing)
        })
        .await;

    let refused = race(&cluster, &orders, &pricing).await;
    assert_eq!(refused.iter().filter(|e| e.is_none()).count(), 1);
    assert!(
        refused
            .iter()
            .flatten()
            .all(|e| *e == Error::UsedUp { code: code.clone() })
    );
    cluster
        .on(1, async || assert_uses(&influencers, 1).await)
        .await;
}

#[tokio::test]
async fn three_servers_sweeping_expire_each_reservation_once() {
    let cluster = cluster(3).await;
    let sale = cluster
        .on(0, async || {
            let sale = Discount::automatic("Winter sale")
                .percent(10)
                .await
                .unwrap();
            let pricing = Discount::price(shirt()).await.unwrap();
            for order in orders(20).await {
                order.reserve_discounts(&pricing).await.unwrap();
                expire(&order).await;
            }
            sale
        })
        .await;

    let expired = cluster
        .race(3, |_| Box::pin(async { Discount::sweep().await.unwrap() }))
        .await;
    assert_eq!(expired.iter().sum::<u64>(), 20);
    cluster
        .on(1, async || {
            assert_eq!(
                events::<DiscountReleased>("DiscountReleased").await.len(),
                20
            );
            assert_uses(&sale, 0).await;
        })
        .await;
}

#[tokio::test]
async fn the_sweep_command_runs_every_minute_and_says_how_many_expired() {
    let cluster = cluster(1).await;
    let app = &cluster.apps[0];
    app.command("discount:sweep")
        .await
        .assert_successful()
        .assert_error_output_contains("Expired 0 reservations.");
    app.command("schedule:list")
        .await
        .assert_successful()
        .assert_output_contains("discount:sweep");
}

#[tokio::test]
async fn an_order_with_no_redemptions_has_nothing_to_commit_or_release() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let order = order().await;
            assert!(order.commit_discounts().await.unwrap().is_empty());
            assert!(order.release_discounts().await.unwrap().is_empty());
            expire(&order).await;
            testing::assert_redeemed(&order, &[]).await;
            assert_eq!(Discount::sweep().await.unwrap(), 0);
        })
        .await;
}

#[test]
fn a_test_basket_is_in_usd() {
    let basket = basket([("TSHIRT", 2, "19.00"), ("MUG", 1, "12.00")]);
    assert_eq!(basket.currency, Currency::of("USD").unwrap());
    assert_eq!(basket.lines.len(), 2);
    assert_eq!(
        (basket.lines[0].quantity, basket.lines[0].unit),
        (2, usd("19.00"))
    );
}

#[cfg(feature = "organization")]
#[tokio::test]
async fn another_organizations_discount_is_refused() {
    use laravel_organization::Organization;

    let organization = |id: i64| -> Organization {
        serde_json::from_value(serde_json::json!({
            "id": id, "owner_id": 1, "name": "Acme", "slug": format!("acme-{id}"),
            "personal": false, "settings": {}, "deleted_at": null, "suspended_at": null,
            "created_at": "2026-12-13T09:00:00Z", "updated_at": "2026-12-13T09:00:00Z",
        }))
        .unwrap()
    };
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            organization(42).make_current();
            let sale = Discount::automatic("Winter sale")
                .percent(10)
                .await
                .unwrap();
            let pricing = Discount::price(shirt()).await.unwrap();
            organization(43).make_current();
            let refused = order().await.reserve_discounts(&pricing).await.unwrap_err();
            assert_eq!(
                error(&refused),
                Error::NotInOrganization {
                    discount_id: sale.id
                }
            );
            assert_uses(&sale, 0).await;
        })
        .await;
}
