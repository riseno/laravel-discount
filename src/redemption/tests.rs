//! Reserve, commit, release and sweep, on a cluster. They reserve a pricing built here, as step
//! 3's `Discount::price` would give it, since an app can't build one.

use laravel::db::{self, col, values};
use laravel::time::ExactDuration;
use laravel_currency::Money;

use crate::common::{Cluster, Order, cluster, error, events, order, usd};
use crate::prelude::*;
use crate::pricing::split;
use crate::redemption::clock;
use crate::testing::{assert_uses, basket, expire};
use crate::{Applied, DiscountRedeemed, DiscountReleased, Error, ReleaseReason};

/// The pricing of `basket` with `discounts` applied, by their code if they have one, each taking
/// 1.00 off.
pub(crate) fn pricing(
    basket: &Basket,
    discounts: &[(&Discount, Option<&DiscountCode>)],
) -> Pricing {
    let mut pricing = Pricing::of(basket).unwrap();
    for (discount, code) in discounts {
        let costs: Vec<Money> = pricing.lines.iter().map(|line| line.total).collect();
        let shares = split(usd("1.00"), &costs).unwrap();
        let applied = Applied {
            discount_id: discount.id,
            code: code.map(|code| code.code.clone()),
            code_id: code.map(|code| code.id),
            title: discount.title.clone(),
            kind: discount.kind,
            class: discount.class,
            amount: usd("0.00"),
        };
        pricing.take(applied, &shares).unwrap();
    }
    pricing
}

pub(crate) async fn automatic(title: &str) -> Discount {
    Discount::create()
        .title(title)
        .method(DiscountMethod::Automatic)
        .kind(DiscountKind::PercentOff)
        .class(DiscountClass::Order)
        .percent_off(10)
        .await
        .unwrap()
}

pub(crate) async fn coded(code: &str) -> (Discount, DiscountCode) {
    let discount = Discount::create()
        .title(code)
        .method(DiscountMethod::Code)
        .kind(DiscountKind::PercentOff)
        .class(DiscountClass::Order)
        .percent_off(10)
        .await
        .unwrap();
    let code = DiscountCode::create()
        .discount_id(discount.id)
        .code(code)
        .await
        .unwrap();
    (discount, code)
}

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

async fn orders(n: usize) -> Vec<Order> {
    let mut orders = Vec::with_capacity(n);
    for _ in 0..n {
        orders.push(order().await);
    }
    orders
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
async fn a_reservation_is_committed_then_released_with_its_events() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (summer, code) = coded("SUMMER10").await;
            let order = order().await;
            let pricing = pricing(&shirt().customer("ada"), &[(&summer, Some(&code))]);

            let reserved = order.reserve_discounts(&pricing).await.unwrap();
            assert_eq!(reserved.len(), 1);
            let redemption = &reserved[0];
            assert_eq!(redemption.status, RedemptionStatus::Reserved);
            assert_eq!(
                (redemption.code.as_deref(), redemption.customer.as_deref()),
                (Some("SUMMER10"), Some("ada"))
            );
            assert_eq!(redemption.amount, usd("1.00"));
            assert_uses(&summer, 1).await;
            assert_eq!(customer_uses(&summer, "ada").await, 1);

            let committed = order.commit_discounts().await.unwrap();
            assert_eq!(committed[0].status, RedemptionStatus::Committed);
            let redeemed = events::<DiscountRedeemed>("DiscountRedeemed").await;
            assert_eq!(
                redeemed,
                [DiscountRedeemed {
                    id: redeemed[0].id.clone(),
                    redemption_id: redemption.id,
                    discount_id: summer.id,
                    code: Some("SUMMER10".into()),
                    customer: Some("ada".into()),
                    source_type: "orders".into(),
                    source_id: order.id.cast_signed(),
                    amount: usd("1.00"),
                }]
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
            assert_uses(&summer, 1).await;

            let released = order.release_discounts().await.unwrap();
            assert_eq!(released[0].status, RedemptionStatus::Released);
            assert_eq!(released[0].active_key, None);
            assert_uses(&summer, 0).await;
            assert_eq!(customer_uses(&summer, "ada").await, 0);
            let code = DiscountCode::query()
                .filter(DiscountCode::id.eq(code.id))
                .first()
                .await
                .unwrap()
                .unwrap();
            assert_eq!(code.uses, 0);
            let ended = events::<DiscountReleased>("DiscountReleased").await;
            assert_eq!(
                ended,
                [DiscountReleased {
                    id: ended[0].id.clone(),
                    redemption_id: redemption.id,
                    discount_id: summer.id,
                    code: Some("SUMMER10".into()),
                    customer: Some("ada".into()),
                    source_type: "orders".into(),
                    source_id: order.id.cast_signed(),
                    amount: usd("1.00"),
                    reason: ReleaseReason::Released,
                    redeemed: true,
                }]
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
            let (summer, code) = coded("SUMMER10").await;
            let sale = automatic("Winter sale").await;
            let order = order().await;
            let both = pricing(
                &shirt().customer("ada"),
                &[(&summer, Some(&code)), (&sale, None)],
            );

            let first = order.reserve_discounts(&both).await.unwrap();
            let again = order.reserve_discounts(&both).await.unwrap();
            assert_eq!(
                first.iter().map(|r| r.id).collect::<Vec<_>>(),
                again.iter().map(|r| r.id).collect::<Vec<_>>(),
                "the same pricing keeps its redemptions"
            );
            assert_uses(&summer, 1).await;
            assert_uses(&sale, 1).await;

            let bob = pricing(&shirt().customer("bob"), &[(&summer, Some(&code))]);
            let now = order.reserve_discounts(&bob).await.unwrap();
            assert_eq!(now.len(), 1);
            assert_ne!(now[0].id, first[0].id, "another customer claims anew");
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
async fn a_refused_discount_rolls_back_the_others() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let sale = automatic("Winter sale").await;
            let (summer, code) = coded("SUMMER10").await;
            discounts(summer.id)
                .update(values! { max_uses: 2, max_uses_per_customer: 1 })
                .await
                .unwrap();
            let ada = pricing(&shirt().customer("ada"), &[(&summer, Some(&code))]);
            order().await.reserve_discounts(&ada).await.unwrap();

            let order = order().await;
            let again = pricing(
                &shirt().customer("ada"),
                &[(&sale, None), (&summer, Some(&code))],
            );
            let refused = order.reserve_discounts(&again).await.unwrap_err();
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
            let bob = pricing(
                &shirt().customer("bob"),
                &[(&sale, None), (&summer, Some(&code))],
            );
            let refused = order.reserve_discounts(&bob).await.unwrap_err();
            assert_eq!(
                error(&refused),
                Error::UsedUp {
                    code: "SUMMER10".into()
                }
            );

            assert_uses(&sale, 0).await;
            assert_uses(&summer, 1).await;
            assert_eq!(order.redemptions().count().await.unwrap(), 0);

            discounts(summer.id)
                .update(values! { max_uses: None::<i64> })
                .await
                .unwrap();
            let guest = pricing(&shirt(), &[(&summer, Some(&code))]);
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
async fn a_discount_out_of_its_window_is_refused() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let sale = automatic("Winter sale").await;
            let order = order().await;
            let pricing = pricing(&shirt(), &[(&sale, None)]);

            discounts(sale.id)
                .update(values! { ends_at: clock::later(-1).unwrap() })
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
                .update(values! { starts_at: clock::later(3600).unwrap(), ends_at: None::<String> })
                .await
                .unwrap();
            let refused = order.reserve_discounts(&pricing).await.unwrap_err();
            assert_eq!(
                error(&refused),
                Error::NotStarted {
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
            let (summer, code) = coded("SUMMER10").await;
            let order = order().await;
            let pricing = pricing(&shirt(), &[(&summer, Some(&code))]);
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
            assert!(order.commit_discounts().await.unwrap().is_empty());
        })
        .await;
}

#[tokio::test]
async fn a_reservation_lasts_a_second_to_30_days() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let sale = automatic("Winter sale").await;
            let order = order().await;
            let pricing = pricing(&shirt(), &[(&sale, None)]);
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
            let sale = automatic("Winter sale").await;
            discounts(sale.id)
                .update(values! { max_uses: 5 })
                .await
                .unwrap();
            let pricing = pricing(&shirt(), &[(&sale, None)]);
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
            let (summer, code) = coded("SUMMER10").await;
            discounts(summer.id)
                .update(values! { max_uses_per_customer: 1 })
                .await
                .unwrap();
            let pricing = pricing(&shirt().customer("ada"), &[(&summer, Some(&code))]);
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
    let (summer, orders, pricing) = cluster
        .on(0, async || {
            let (summer, code) = coded("BULK-0001").await;
            db::table("discount_codes")
                .filter(col("id").eq(code.id))
                .update(values! { max_uses: 1 })
                .await
                .unwrap();
            let pricing = pricing(&shirt(), &[(&summer, Some(&code))]);
            (summer, orders(12).await, pricing)
        })
        .await;

    let refused = race(&cluster, &orders, &pricing).await;
    assert_eq!(refused.iter().filter(|e| e.is_none()).count(), 1);
    assert!(refused.iter().flatten().all(|e| *e
        == Error::UsedUp {
            code: "BULK-0001".into()
        }));
    cluster.on(1, async || assert_uses(&summer, 1).await).await;
}

#[tokio::test]
async fn three_servers_sweeping_expire_each_reservation_once() {
    let cluster = cluster(3).await;
    let sale = cluster
        .on(0, async || {
            let sale = automatic("Winter sale").await;
            let pricing = pricing(&shirt(), &[(&sale, None)]);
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
            let sale = automatic("Winter sale").await;
            let pricing = pricing(&shirt(), &[(&sale, None)]);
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
