//! The models and the tables' guards, codes without case, redemptions' orders, and the inbox, on
//! a migrated database.

mod common;

use common::{Order, cluster, error, order, usd};
use laravel::db::{self, col, values};
use laravel::time::Timestamp;
use laravel_discount::prelude::*;
use laravel_discount::{DiscountItem, Inbox, ItemRole, Percent};

async fn percent_off(title: &str) -> Discount {
    Discount::create()
        .title(title)
        .method(DiscountMethod::Code)
        .kind(DiscountKind::PercentOff)
        .class(DiscountClass::Order)
        .percent_off(10)
        .await
        .unwrap()
}

#[tokio::test]
async fn models_read_back_the_tables_defaults() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let summer = percent_off("Summer").await;
            let read = Discount::find(summer.id).await.unwrap().unwrap();
            assert_eq!(read.organization_id, 0);
            assert_eq!(read.percent_off, Percent::of(10));
            assert_eq!(read.amount_off.money(), None);
            assert_eq!(read.min_subtotal.money(), None);
            assert_eq!((read.uses, read.max_uses, read.starts_at), (0, None, None));
            assert!(!read.combines_with(DiscountClass::Shipping));

            let ten_off = Discount::create()
                .title("Ten off")
                .method(DiscountMethod::Automatic)
                .kind(DiscountKind::AmountOff)
                .class(DiscountClass::Product)
                .amount_off(usd("10.00"))
                .min_subtotal(usd("50.00"))
                .combines_with_shipping(true)
                .await
                .unwrap();
            let read = Discount::find(ten_off.id).await.unwrap().unwrap();
            assert_eq!(read.amount_off.money(), Some(usd("10.00")));
            assert_eq!(read.min_subtotal.money(), Some(usd("50.00")));
            assert!(!read.percent_off.is_some());
            assert!(read.combines_with(DiscountClass::Shipping));

            DiscountItem::create()
                .discount_id(ten_off.id)
                .role(ItemRole::Discounted)
                .item(Item::tag("summer"))
                .await
                .unwrap();
            let items = read.items().get().await.unwrap();
            assert_eq!(
                items.iter().map(|row| &row.item).collect::<Vec<_>>(),
                [&Item::tag("summer")]
            );
            let again = DiscountItem::create()
                .discount_id(ten_off.id)
                .role(ItemRole::Discounted)
                .item(Item::tag("summer"))
                .await;
            assert!(again.is_err(), "a discount has each item once");

            read.delete().await.unwrap();
            assert_eq!(DiscountItem::query().count().await.unwrap(), 0);
        })
        .await;
}

#[tokio::test]
async fn codes_are_kept_upper_case_and_unique_without_case() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let summer = percent_off("Summer").await;
            let code = DiscountCode::create()
                .discount_id(summer.id)
                .code(" summer10 ")
                .await
                .unwrap();
            assert_eq!((code.code.as_str(), code.uses), ("SUMMER10", 0));

            let taken = DiscountCode::create()
                .discount_id(summer.id)
                .code("Summer10")
                .await;
            assert!(taken.is_err(), "an organization has each code once");

            let found = Discount::find_by_code("sUmMeR10 ").await.unwrap();
            assert_eq!(found.map(|discount| discount.id), Some(summer.id));
            assert!(Discount::find_by_code("WINTER").await.unwrap().is_none());
            assert_eq!(summer.codes().count().await.unwrap(), 1);
        })
        .await;
}

#[tokio::test]
async fn the_checks_refuse_uses_below_zero() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let summer = percent_off("Summer").await;
            let below = db::table("discounts")
                .filter(col("id").eq(summer.id))
                .update(values! { uses: -1 })
                .await;
            assert!(
                below.is_err(),
                "the check refuses a discount's uses below 0"
            );

            let code = DiscountCode::create()
                .discount_id(summer.id)
                .code("SUMMER10")
                .await
                .unwrap();
            let below = db::table("discount_codes")
                .filter(col("id").eq(code.id))
                .update(values! { uses: -1 })
                .await;
            assert!(below.is_err(), "the check refuses a code's uses below 0");

            let below = db::table("discount_customer_uses")
                .insert(values! { discount_id: summer.id, customer: "42", uses: -1 })
                .await;
            assert!(
                below.is_err(),
                "the check refuses a customer's uses below 0"
            );
        })
        .await;
}

#[tokio::test]
async fn an_order_has_one_live_redemption_of_a_discount() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let summer = percent_off("Summer").await;
            let (mine, theirs) = (order().await, order().await);
            let redeem = async |order: &Order, status: RedemptionStatus| {
                let source_id = i64::try_from(order.id).unwrap();
                let live = matches!(
                    status,
                    RedemptionStatus::Reserved | RedemptionStatus::Committed
                );
                let id = db::table("discount_redemptions")
                    .insert_get_id(
                        values! {
                            discount_id: summer.id,
                            source_type: "orders",
                            source_id: source_id,
                            status: status,
                            amount_amount: 190,
                            amount_currency: "USD",
                            active_key: live.then(|| format!("{}:orders:{source_id}", summer.id)),
                            expires_at: Timestamp::now(),
                            created_at: Timestamp::now(),
                            updated_at: Timestamp::now(),
                        },
                        "id",
                    )
                    .await?;
                Ok::<_, laravel::Error>(Redemption::find(id).await?.unwrap())
            };
            let reserved = redeem(&mine, RedemptionStatus::Reserved).await.unwrap();
            redeem(&mine, RedemptionStatus::Released).await.unwrap();
            redeem(&theirs, RedemptionStatus::Committed).await.unwrap();
            assert_eq!(reserved.amount, usd("1.90"));

            let live = mine.redemptions().get().await.unwrap();
            assert_eq!(live.iter().map(|r| r.id).collect::<Vec<_>>(), [reserved.id]);
            let source = reserved.source::<Order>().await.unwrap();
            assert_eq!(source.map(|order| order.id), Some(mine.id));

            let twice = redeem(&mine, RedemptionStatus::Committed).await;
            assert!(twice.is_err(), "an order holds one use of a discount");
        })
        .await;
}

#[tokio::test]
async fn the_inbox_runs_work_once_per_consumer() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let runs = std::sync::atomic::AtomicU32::new(0);
            let work = async || {
                runs.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(())
            };
            assert!(Inbox::once("report", "01JEVENT", work).await.unwrap());
            assert!(!Inbox::once("report", "01JEVENT", work).await.unwrap());
            assert!(Inbox::once("email", "01JEVENT", work).await.unwrap());
            assert_eq!(runs.into_inner(), 2);

            let failed = Inbox::once("audit", "01JEVENT", async || {
                Err(laravel::Error::msg("the audit log is down"))
            })
            .await;
            assert!(failed.is_err());
            assert!(
                Inbox::once("audit", "01JEVENT", async || Ok(()))
                    .await
                    .unwrap(),
                "a failure leaves the event to try again"
            );
        })
        .await;
}

#[tokio::test]
async fn the_inbox_refuses_a_name_its_columns_would_cut() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let ran = std::sync::atomic::AtomicU32::new(0);
            let work = async || {
                ran.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(())
            };
            let (long_consumer, long_event) = ("c".repeat(129), "e".repeat(27));
            for (consumer, event) in [
                (long_consumer.as_str(), "01JEVENT"),
                ("report", &long_event),
            ] {
                let refused = Inbox::once(consumer, event, work).await.unwrap_err();
                assert!(
                    matches!(error(&refused), Error::Invalid { .. }),
                    "{refused}"
                );
            }
            assert_eq!(ran.load(std::sync::atomic::Ordering::Relaxed), 0);
            assert!(
                Inbox::once(&"c".repeat(128), &"e".repeat(26), work)
                    .await
                    .unwrap()
            );
        })
        .await;
}

#[cfg(feature = "organization")]
#[tokio::test]
async fn discounts_and_codes_are_made_in_the_current_organization() {
    use laravel_organization::Organization;

    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let acme: Organization = serde_json::from_value(serde_json::json!({
                "id": 42, "owner_id": 1, "name": "Acme", "slug": "acme", "personal": false,
                "settings": {}, "deleted_at": null, "suspended_at": null,
                "created_at": "2026-12-13T09:00:00Z", "updated_at": "2026-12-13T09:00:00Z",
            }))
            .unwrap();
            acme.make_current();
            let summer = percent_off("Summer").await;
            let code = DiscountCode::create()
                .discount_id(summer.id)
                .code("SUMMER10")
                .await
                .unwrap();
            assert_eq!((summer.organization_id, code.organization_id), (42, 42));
            assert!(Discount::find_by_code("summer10").await.unwrap().is_some());

            Organization::forget_current();
            assert!(
                Discount::find_by_code("summer10").await.unwrap().is_none(),
                "another organization's code isn't found"
            );
        })
        .await;
}
