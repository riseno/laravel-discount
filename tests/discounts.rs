//! Making discounts and their codes: the kinds and classes, the refusals, codes without case, bulk
//! codes, and several servers making codes at once.

mod common;

use std::collections::HashSet;

use common::{cluster, error, usd};
use laravel::db;
use laravel::time::Timestamp;
use laravel_discount::prelude::*;
use laravel_discount::{DiscountItem, ItemRole, PendingDiscount, Percent};

/// The roles and items a discount was written with.
async fn items(discount: &Discount) -> HashSet<(ItemRole, Item)> {
    let rows: Vec<DiscountItem> = discount.items().get().await.unwrap();
    rows.into_iter().map(|row| (row.role, row.item)).collect()
}

/// How many discounts, codes and items there are.
async fn written() -> (u64, u64, u64) {
    (
        Discount::query().count().await.unwrap(),
        DiscountCode::query().count().await.unwrap(),
        DiscountItem::query().count().await.unwrap(),
    )
}

#[tokio::test]
async fn each_kind_makes_its_kind_and_class() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let summer = Discount::code(" summer10 ").percent(10).await.unwrap();
            assert_eq!(
                (summer.method, summer.kind, summer.class),
                (
                    DiscountMethod::Code,
                    DiscountKind::PercentOff,
                    DiscountClass::Order
                )
            );
            assert_eq!(
                (summer.title.as_str(), &summer.percent_off),
                ("SUMMER10", &Percent::of(10))
            );
            let code = summer.codes().get().await.unwrap();
            assert_eq!(
                code.iter()
                    .map(|code| code.code.as_str())
                    .collect::<Vec<_>>(),
                ["SUMMER10"]
            );
            assert_eq!(
                (summer.max_uses, summer.max_uses_per_customer),
                (None, None)
            );

            let ten_off = Discount::code("TENOFF")
                .title("Ten off shirts")
                .amount(usd("10.00"))
                .on([
                    Item::tag("shirt"),
                    Item::tag("shirt"),
                    Item::id("TSHIRT-S-RED"),
                ])
                .min_subtotal(usd("50.00"))
                .min_quantity(2)
                .max_uses(100)
                .once_per_customer()
                .combines_with(DiscountClass::Shipping)
                .create()
                .await
                .unwrap();
            assert_eq!(
                (ten_off.kind, ten_off.class, ten_off.title.as_str()),
                (
                    DiscountKind::AmountOff,
                    DiscountClass::Product,
                    "Ten off shirts"
                )
            );
            assert_eq!(ten_off.amount_off.money(), Some(usd("10.00")));
            assert_eq!(ten_off.min_subtotal.money(), Some(usd("50.00")));
            assert_eq!(
                (
                    ten_off.min_quantity,
                    ten_off.max_uses,
                    ten_off.max_uses_per_customer
                ),
                (Some(2), Some(100), Some(1)),
                "once per customer is one use each"
            );
            assert!(ten_off.combines_with(DiscountClass::Shipping));
            assert!(!ten_off.combines_with(DiscountClass::Order));
            assert_eq!(
                items(&ten_off).await,
                HashSet::from([
                    (ItemRole::Discounted, Item::tag("shirt")),
                    (ItemRole::Discounted, Item::id("TSHIRT-S-RED")),
                ]),
                "each item is written once"
            );

            let starts_at = Timestamp::now();
            let ship_free = Discount::code("SHIPFREE")
                .free_shipping()
                .starts_at(starts_at)
                .ends_at(starts_at + 720.hours())
                .combines_with(DiscountClass::Product)
                .combines_with(DiscountClass::Order)
                .await
                .unwrap();
            assert_eq!(
                (ship_free.kind, ship_free.class),
                (DiscountKind::FreeShipping, DiscountClass::Shipping)
            );
            assert!(ship_free.combines_with(DiscountClass::Product));
            assert!(ship_free.combines_with(DiscountClass::Order));
            assert!(ship_free.ends_at.is_some_and(|ends_at| ends_at > starts_at));

            let socks = Discount::automatic("Socks on us")
                .buy(2, [Item::tag("shirt")])
                .get(1, [Item::tag("socks")])
                .await
                .unwrap();
            assert_eq!(
                (socks.method, socks.kind, socks.class),
                (
                    DiscountMethod::Automatic,
                    DiscountKind::BuyXGetY,
                    DiscountClass::Product
                )
            );
            assert_eq!((socks.buy_quantity, socks.get_quantity), (Some(2), Some(1)));
            assert!(!socks.percent_off.is_some(), "the Y is free");
            assert_eq!(
                items(&socks).await,
                HashSet::from([
                    (ItemRole::Bought, Item::tag("shirt")),
                    (ItemRole::Discounted, Item::tag("socks")),
                ])
            );
            assert_eq!(socks.codes().count().await.unwrap(), 0);

            let half_off = Discount::automatic("Second shirt half off")
                .buy(1, [Item::tag("shirt")])
                .get(1, [Item::tag("shirt")])
                .percent("50.0")
                .await
                .unwrap();
            assert_eq!(
                (half_off.kind, half_off.percent_off),
                (DiscountKind::BuyXGetY, Percent::of(50))
            );

            let sale = Discount::automatic("Summer sale")
                .percent(20)
                .on([Item::tag("summer")])
                .await
                .unwrap();
            assert_eq!(
                (sale.method, sale.kind, sale.class),
                (
                    DiscountMethod::Automatic,
                    DiscountKind::PercentOff,
                    DiscountClass::Product
                )
            );
        })
        .await;
}

#[tokio::test]
async fn every_refusal_writes_nothing() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let now = Timestamp::now();
            let shirts = || [Item::tag("shirt")];
            let refusals: Vec<(PendingDiscount, &str)> = vec![
                (
                    Discount::code("SUMMER10"),
                    "Discount::code(\"SUMMER10\") takes nothing off",
                ),
                (
                    Discount::code("SUMMER10").amount(usd("10.00")).percent(10),
                    "has .amount(..) and .percent(..)",
                ),
                (
                    Discount::automatic("Everything")
                        .free_shipping()
                        .buy(1, shirts())
                        .get(1, shirts()),
                    "has .free_shipping() and .buy(..).get(..)",
                ),
                (Discount::code("SUMMER10").percent(120), ".percent(120)"),
                (Discount::code("SUMMER10").percent(0), ".percent(0)"),
                (Discount::code("SUMMER10").percent("12,5"), ".percent(12,5)"),
                (
                    Discount::automatic("Socks")
                        .buy(1, shirts())
                        .get(1, shirts())
                        .percent(101),
                    ".percent(101)",
                ),
                (Discount::code("TENOFF").amount(usd("0.00")), ".amount("),
                (
                    Discount::code("TENOFF")
                        .amount(usd("10.00"))
                        .min_subtotal(usd("-1.00")),
                    ".min_subtotal(",
                ),
                (
                    Discount::code("SUMMER10").percent(10).min_quantity(0),
                    ".min_quantity(0)",
                ),
                (
                    Discount::code("SUMMER10")
                        .percent(10)
                        .max_uses(1_000_000_001),
                    ".max_uses(",
                ),
                (
                    Discount::code("SUMMER10")
                        .percent(10)
                        .max_uses_per_customer(-1),
                    ".max_uses_per_customer(-1)",
                ),
                (Discount::automatic("Socks").buy(1, shirts()), "no .get(..)"),
                (Discount::automatic("Socks").get(1, shirts()), "no .buy(..)"),
                (
                    Discount::automatic("Socks")
                        .buy(0, shirts())
                        .get(1, shirts()),
                    ".buy(0, ..)",
                ),
                (
                    Discount::automatic("Socks").buy(1, shirts()).get(1, []),
                    ".get(1, ..) has no items",
                ),
                (
                    Discount::automatic("Socks")
                        .buy(1, shirts())
                        .get(1, shirts())
                        .on(shirts()),
                    "has .on(..) and .buy(..).get(..)",
                ),
                (
                    Discount::code("SUMMER10")
                        .percent(10)
                        .starts_at(now)
                        .ends_at(now),
                    ".starts_at(",
                ),
                (
                    Discount::code("SUMMER 10").percent(10),
                    "Discount::code(\"SUMMER 10\")",
                ),
                (Discount::code("  ").percent(10), "isn't 1 to 64"),
                (Discount::code("S".repeat(65)).percent(10), "isn't 1 to 64"),
                (Discount::code("SUMMÉR").percent(10), "isn't 1 to 64"),
                (Discount::automatic(" ").percent(10), "title isn't 1 to 255"),
                (
                    Discount::code("SUMMER10")
                        .percent(10)
                        .title("é".repeat(256)),
                    "title isn't 1 to 255",
                ),
                (
                    Discount::code("SUMMER10").percent(10).prefix("INF-"),
                    "give them to Discount::bulk",
                ),
                (
                    Discount::automatic("Sale").percent(10).length(8),
                    "give them to Discount::bulk",
                ),
                (
                    Discount::bulk("Influencers", 0).percent(10),
                    "Discount::bulk(\"Influencers\", 0)",
                ),
                (
                    Discount::bulk("Influencers", 10_001).percent(10),
                    "10,000 codes",
                ),
                (
                    Discount::bulk("Influencers", 5).percent(10).length(7),
                    ".length(7)",
                ),
                (
                    Discount::bulk("Influencers", 5).percent(10).length(33),
                    ".length(33)",
                ),
                (
                    Discount::bulk("Influencers", 5)
                        .percent(10)
                        .prefix("X".repeat(33))
                        .length(32),
                    "up to 64",
                ),
                (
                    Discount::bulk("Influencers", 5).percent(10).prefix("IN F"),
                    ".prefix(\"IN F\")",
                ),
            ];
            for (pending, says) in refusals {
                let refused = pending.await.unwrap_err();
                assert!(refused.is_invalid(), "{refused}");
                let refused = error(&refused);
                assert!(
                    refused.to_string().contains(says),
                    "{refused} doesn't say {says}"
                );
            }
            assert_eq!(written().await, (0, 0, 0));
        })
        .await;
}

#[tokio::test]
async fn a_code_is_one_code_in_any_case() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            Discount::code("summer10").percent(10).await.unwrap();
            let taken = Discount::code("SUMMER10")
                .amount(usd("5.00"))
                .on([Item::tag("summer")])
                .await
                .unwrap_err();
            assert!(matches!(error(&taken), Error::CodeTaken { code } if code == "SUMMER10"));
            assert_eq!(written().await, (1, 1, 0), "the taken code writes nothing");
        })
        .await;
}

#[tokio::test]
async fn bulk_codes_are_unique_single_use_and_carry_the_prefix() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let influencers = Discount::bulk("Influencers", 500)
                .prefix(" inf-")
                .percent(15)
                .await
                .unwrap();
            assert_eq!(
                (
                    influencers.method,
                    influencers.title.as_str(),
                    influencers.max_uses
                ),
                (DiscountMethod::Code, "Influencers", None)
            );
            let codes = influencers.codes().get().await.unwrap();
            let unique: HashSet<&str> = codes.iter().map(|code| code.code.as_str()).collect();
            assert_eq!((codes.len(), unique.len()), (500, 500));
            for code in &codes {
                assert_eq!(
                    (code.code.len(), code.max_uses),
                    (14, Some(1)),
                    "10 after the prefix"
                );
                assert!(code.code.starts_with("INF-"), "{}", code.code);
                assert_eq!(code.code, code.code.to_uppercase());
            }
            let found = Discount::find_by_code(&codes[0].code.to_lowercase())
                .await
                .unwrap();
            assert_eq!(found.map(|discount| discount.id), Some(influencers.id));

            let long = Discount::bulk("Long", 3)
                .length(32)
                .free_shipping()
                .await
                .unwrap();
            let codes = long.codes().get().await.unwrap();
            assert!(codes.iter().all(|code| code.code.len() == 32));
        })
        .await;
}

#[tokio::test]
async fn servers_making_one_code_at_once_make_one() {
    let cluster = cluster(3).await;
    let made = cluster
        .race(6, |_| {
            Box::pin(async {
                Discount::code("SUMMER10")
                    .percent(10)
                    .on([Item::tag("summer")])
                    .await
                    .map(|discount| discount.id)
                    .map_err(|taken| error(&taken))
            })
        })
        .await;
    let (made, taken): (Vec<_>, Vec<_>) = made.into_iter().partition(Result::is_ok);
    assert_eq!(made.len(), 1, "{taken:?}");
    for taken in taken {
        assert!(matches!(taken, Err(Error::CodeTaken { code }) if code == "SUMMER10"));
    }
    cluster
        .on(1, async || {
            assert_eq!(written().await, (1, 1, 1), "a taken code leaves nothing")
        })
        .await;
}

#[tokio::test]
async fn servers_making_bulk_codes_at_once_make_them_all() {
    let cluster = cluster(3).await;
    let made = cluster
        .race(3, |i| {
            Box::pin(async move {
                Discount::bulk(format!("Influencers {i}"), 200)
                    .prefix("INF-")
                    .length(8)
                    .percent(15)
                    .await
                    .map(|discount| discount.id)
                    .map_err(|failed| error(&failed))
            })
        })
        .await;
    assert!(made.iter().all(Result::is_ok), "{made:?}");
    cluster
        .on(2, async || {
            let codes = db::table("discount_codes")
                .pluck::<String>("code")
                .await
                .unwrap();
            let unique: HashSet<&String> = codes.iter().collect();
            assert_eq!((codes.len(), unique.len()), (600, 600));
        })
        .await;
}

#[cfg(feature = "organization")]
#[tokio::test]
async fn each_organization_has_its_own_codes() {
    use laravel_organization::Organization;

    let organization = |id: i64, slug: &str| -> Organization {
        serde_json::from_value(serde_json::json!({
            "id": id, "owner_id": 1, "name": slug, "slug": slug, "personal": false,
            "settings": {}, "deleted_at": null, "suspended_at": null,
            "created_at": "2026-12-13T09:00:00Z", "updated_at": "2026-12-13T09:00:00Z",
        }))
        .unwrap()
    };
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            organization(42, "acme").make_current();
            let acme = Discount::code("SUMMER10").percent(10).await.unwrap();
            organization(43, "globex").make_current();
            let globex = Discount::code("summer10").percent(20).await.unwrap();
            assert_eq!((acme.organization_id, globex.organization_id), (42, 43));
            let taken = Discount::code("SUMMER10").percent(30).await.unwrap_err();
            assert!(taken.is_code_taken());

            let bulk = Discount::bulk("Influencers", 3).percent(15).await.unwrap();
            let codes = bulk.codes().get().await.unwrap();
            assert!(codes.iter().all(|code| code.organization_id == 43));
            Organization::forget_current();
            assert_eq!(written().await.1, 5);
        })
        .await;
}
