//! Pricing a basket: each kind to the cent, the window by the database's clock, every refusal,
//! choosing and combining, and the order the classes apply in, on a migrated database.

mod common;

use common::{cluster, error, usd};
use laravel::db::{self, col, values};
use laravel::time::{Timestamp, ToSpan};
use laravel_discount::prelude::*;
use laravel_discount::{DiscountItem, ItemRole, Percent, testing};

/// $78.99 in 3 lines: 2 shirts at $25.00, a hat at $19.99, 3 socks at $3.00.
fn basket() -> Basket {
    Basket::new(Currency::of("USD").unwrap())
        .line(Line::new("SHIRT", 2, usd("25.00")).tags(["shirt"]))
        .line(Line::new("HAT", 1, usd("19.99")).tags(["hat"]))
        .line(Line::new("SOCKS", 3, usd("3.00")).tags(["socks"]))
}

fn one(unit: &str) -> Basket {
    Basket::new(Currency::of("USD").unwrap()).line(Line::new("HAT", 1, usd(unit)))
}

/// Give `discount` the code `code`.
async fn code(discount: &Discount, code: &str) {
    DiscountCode::create()
        .discount_id(discount.id)
        .code(code)
        .await
        .unwrap();
}

/// Have `discount` apply to, or for buy X get Y need, the lines tagged `tag`.
async fn on(discount: &Discount, role: ItemRole, tag: &str) {
    DiscountItem::create()
        .discount_id(discount.id)
        .role(role)
        .item(Item::tag(tag))
        .await
        .unwrap();
}

async fn percent(title: &str, class: DiscountClass, percent: impl Into<Percent>) -> Discount {
    Discount::create()
        .title(title)
        .method(DiscountMethod::Code)
        .kind(DiscountKind::PercentOff)
        .class(class)
        .percent_off(percent.into())
        .await
        .unwrap()
}

async fn amount(title: &str, class: DiscountClass, amount: &str) -> Discount {
    Discount::create()
        .title(title)
        .method(DiscountMethod::Code)
        .kind(DiscountKind::AmountOff)
        .class(class)
        .amount_off(usd(amount))
        .await
        .unwrap()
}

/// Each line's discount.
fn off(pricing: &Pricing) -> Vec<Money> {
    pricing.lines.iter().map(|line| line.discount).collect()
}

fn codes(pricing: &Pricing) -> Vec<Option<&str>> {
    pricing.applied.iter().map(|a| a.code.as_deref()).collect()
}

#[tokio::test]
async fn each_kind_takes_its_share_of_the_lines_to_the_cent() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let ten = amount("Ten off", DiscountClass::Order, "10.00").await;
            code(&ten, "TEN").await;
            let pricing = Discount::apply("TEN", basket()).await.unwrap();
            assert_eq!(
                off(&pricing),
                [usd("6.33"), usd("2.53"), usd("1.14")],
                "by each line's share, the cents left to the largest remainders"
            );
            assert_eq!(
                (pricing.subtotal, pricing.discount, pricing.total),
                (usd("78.99"), usd("10.00"), usd("68.99"))
            );
            assert!(pricing.applied[0].code_id.is_some());

            let shirts = percent("Shirts", DiscountClass::Product, 10).await;
            on(&shirts, ItemRole::Discounted, "shirt").await;
            code(&shirts, "SHIRTS").await;
            let pricing = Discount::apply("SHIRTS", basket()).await.unwrap();
            assert_eq!(off(&pricing), [usd("5.00"), usd("0.00"), usd("0.00")]);

            let ship = Discount::create()
                .title("Free shipping")
                .method(DiscountMethod::Code)
                .kind(DiscountKind::FreeShipping)
                .class(DiscountClass::Shipping)
                .await
                .unwrap();
            code(&ship, "SHIP").await;
            let pricing = Discount::apply("SHIP", basket()).await.unwrap();
            assert!(pricing.free_shipping);
            assert_eq!((pricing.discount, pricing.applied.len()), (usd("0.00"), 1));

            let socks = Discount::create()
                .title("A shirt, a sock")
                .method(DiscountMethod::Code)
                .kind(DiscountKind::BuyXGetY)
                .class(DiscountClass::Product)
                .buy_quantity(1)
                .get_quantity(1)
                .await
                .unwrap();
            on(&socks, ItemRole::Bought, "shirt").await;
            on(&socks, ItemRole::Discounted, "socks").await;
            code(&socks, "SOCKS").await;
            let pricing = Discount::apply("SOCKS", basket()).await.unwrap();
            assert_eq!(
                off(&pricing),
                [usd("0.00"), usd("0.00"), usd("6.00")],
                "2 shirts bought, 2 socks free"
            );
        })
        .await;
}

#[tokio::test]
async fn percents_round_down_and_amounts_stop_at_the_lines() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let ten = percent("Ten", DiscountClass::Order, 10).await;
            code(&ten, "TEN").await;
            let pricing = Discount::price(one("0.05").code("TEN")).await.unwrap();
            assert_eq!(pricing.total, usd("0.05"), "10% of $0.05 is $0.00");
            assert_eq!(
                pricing.rejected[0].error,
                Error::NothingOff { code: "TEN".into() }
            );

            let eighth = percent(
                "Eighth",
                DiscountClass::Order,
                "12.5".parse::<Percent>().unwrap(),
            )
            .await;
            code(&eighth, "EIGHTH").await;
            let pricing = Discount::apply("EIGHTH", one("19.99")).await.unwrap();
            assert_eq!(pricing.discount, usd("2.49"), "12.5% of $19.99 is $2.49");

            let hundred = amount("Hundred", DiscountClass::Order, "100.00").await;
            code(&hundred, "HUNDRED").await;
            let pricing = Discount::apply("HUNDRED", basket()).await.unwrap();
            assert_eq!(
                (pricing.discount, pricing.total),
                (usd("78.99"), usd("0.00"))
            );
        })
        .await;
}

#[tokio::test]
async fn every_refusal_is_rejected_by_price_and_an_error_from_apply() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let early = percent("Early", DiscountClass::Order, 10).await;
            code(&early, "EARLY").await;
            let late = percent("Late", DiscountClass::Order, 10).await;
            code(&late, "LATE").await;
            let used = percent("Used", DiscountClass::Order, 10).await;
            code(&used, "USED").await;
            let once = percent("Once", DiscountClass::Order, 10).await;
            code(&once, "ONCE").await;
            let shoes = percent("Shoes", DiscountClass::Order, 10).await;
            on(&shoes, ItemRole::Discounted, "shoes").await;
            code(&shoes, "SHOES").await;
            let euro = Discount::create()
                .title("Euro")
                .method(DiscountMethod::Code)
                .kind(DiscountKind::AmountOff)
                .class(DiscountClass::Order)
                .amount_off(Money::of("5.00", "EUR").unwrap())
                .await
                .unwrap();
            code(&euro, "EURO").await;
            let big = amount("Big", DiscountClass::Order, "5.00").await;
            code(&big, "BIG").await;
            let many = amount("Many", DiscountClass::Order, "5.00").await;
            code(&many, "MANY").await;
            let ended = Discount::create()
                .title("Ended sale")
                .method(DiscountMethod::Automatic)
                .kind(DiscountKind::PercentOff)
                .class(DiscountClass::Order)
                .percent_off(50)
                .await
                .unwrap();

            let set = async |discount: &Discount, values| {
                db::table("discounts")
                    .filter(col("id").eq(discount.id))
                    .update(values)
                    .await
                    .unwrap();
            };
            set(&early, values! { starts_at: Timestamp::now() + 24.hours() }).await;
            set(&late, values! { ends_at: Timestamp::now() - 1.hour() }).await;
            set(&ended, values! { ends_at: Timestamp::now() - 1.hour() }).await;
            set(&used, values! { max_uses: 3, uses: 3 }).await;
            set(&once, values! { max_uses_per_customer: 1 }).await;
            set(
                &big,
                values! { min_subtotal_amount: 10000, min_subtotal_currency: "USD" },
            )
            .await;
            set(&many, values! { min_quantity: 7 }).await;
            db::table("discount_customer_uses")
                .insert(values! { discount_id: once.id, customer: "42", uses: 1 })
                .await
                .unwrap();

            let refused = [
                (
                    "nope",
                    None,
                    Error::CodeNotFound {
                        code: "NOPE".into(),
                    },
                ),
                (
                    "early",
                    None,
                    Error::CodeNotFound {
                        code: "EARLY".into(),
                    },
                ),
                (
                    "late",
                    None,
                    Error::Expired {
                        code: "LATE".into(),
                    },
                ),
                (
                    "used",
                    None,
                    Error::UsedUp {
                        code: "USED".into(),
                    },
                ),
                (
                    "once",
                    None,
                    Error::CustomerRequired {
                        code: "ONCE".into(),
                    },
                ),
                (
                    "once",
                    Some(42),
                    Error::AlreadyUsed {
                        code: "ONCE".into(),
                    },
                ),
                (
                    "shoes",
                    None,
                    Error::NoQualifyingItems {
                        code: "SHOES".into(),
                    },
                ),
                (
                    "euro",
                    None,
                    Error::WrongCurrency {
                        code: "EURO".into(),
                        currency: Currency::of("EUR").unwrap(),
                    },
                ),
                (
                    "big",
                    None,
                    Error::MinimumSubtotal {
                        code: "BIG".into(),
                        minimum: usd("100.00"),
                    },
                ),
                (
                    "many",
                    None,
                    Error::MinimumQuantity {
                        code: "MANY".into(),
                        minimum: 7,
                    },
                ),
            ];
            for (entered, customer, refusal) in refused {
                let mut basket = basket();
                if let Some(customer) = customer {
                    basket = basket.customer(customer);
                }
                let pricing = Discount::price(basket.clone().code(entered)).await.unwrap();
                let rejected: Vec<_> = pricing
                    .rejected
                    .iter()
                    .map(|r| (r.code.as_str(), r.error.clone()))
                    .collect();
                assert_eq!(rejected, [(entered, refusal.clone())]);
                assert!(
                    pricing.applied.is_empty(),
                    "the ended sale is left out silently"
                );
                let failed = Discount::apply(entered, &basket).await.unwrap_err();
                assert_eq!(error(&failed), refusal);
            }

            let code_row = DiscountCode::query()
                .filter(DiscountCode::code.eq("BIG"))
                .first()
                .await
                .unwrap()
                .unwrap();
            db::table("discount_codes")
                .filter(col("id").eq(code_row.id))
                .update(values! { max_uses: 1, uses: 1 })
                .await
                .unwrap();
            let failed = Discount::apply("big", one("200.00")).await.unwrap_err();
            assert!(failed.is_used_up(), "a code's own limit counts too");
        })
        .await;
}

#[tokio::test]
async fn buy_x_get_y_gives_the_cheapest_units_away() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let three = Discount::create()
                .title("3 for 2")
                .method(DiscountMethod::Code)
                .kind(DiscountKind::BuyXGetY)
                .class(DiscountClass::Product)
                .buy_quantity(2)
                .get_quantity(1)
                .await
                .unwrap();
            code(&three, "THREE").await;
            let pricing = Discount::apply("THREE", basket()).await.unwrap();
            assert_eq!(
                off(&pricing),
                [usd("0.00"), usd("0.00"), usd("6.00")],
                "6 units make 2 sets of 3, and the 2 cheapest are free"
            );

            let half = Discount::create()
                .title("Second shirt half off")
                .method(DiscountMethod::Code)
                .kind(DiscountKind::BuyXGetY)
                .class(DiscountClass::Product)
                .buy_quantity(1)
                .get_quantity(1)
                .percent_off(50)
                .await
                .unwrap();
            on(&half, ItemRole::Bought, "shirt").await;
            on(&half, ItemRole::Discounted, "shirt").await;
            code(&half, "HALF").await;
            let pricing = Discount::apply("HALF", basket()).await.unwrap();
            assert_eq!(off(&pricing), [usd("12.50"), usd("0.00"), usd("0.00")]);
        })
        .await;
}

#[tokio::test]
async fn a_discount_that_takes_nothing_off_isnt_applied() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            Discount::code("HATS")
                .buy(2, [Item::tag("hat")])
                .get(1, [Item::tag("hat")])
                .await
                .unwrap();
            let failed = Discount::apply("hats", basket()).await.unwrap_err();
            assert!(failed.is_nothing_off(), "one hat isn't a set of 3");

            Discount::automatic("Hats on us")
                .buy(2, [Item::tag("hat")])
                .get(1, [Item::tag("hat")])
                .await
                .unwrap();
            Discount::code("SHIPFREE").free_shipping().await.unwrap();
            let pricing = Discount::price(basket().code("shipfree")).await.unwrap();
            assert_eq!(
                (
                    codes(&pricing),
                    pricing.free_shipping,
                    pricing.rejected.len()
                ),
                (vec![Some("SHIPFREE")], true, 0),
                "an automatic one that saves nothing is left out, and keeps nothing out"
            );

            Discount::code("ALLHATS")
                .percent(100)
                .on([Item::id("HAT")])
                .combines_with(DiscountClass::Order)
                .await
                .unwrap();
            Discount::code("HALFOFF")
                .percent(50)
                .combines_with(DiscountClass::Product)
                .await
                .unwrap();
            let pricing = Discount::price(one("19.99").code("allhats").code("halfoff"))
                .await
                .unwrap();
            assert_eq!(codes(&pricing), [Some("ALLHATS")]);
            assert_eq!(
                (
                    pricing.rejected[0].code.as_str(),
                    &pricing.rejected[0].error
                ),
                (
                    "halfoff",
                    &Error::NothingOff {
                        code: "HALFOFF".into()
                    }
                ),
                "products go first and leave the order nothing"
            );
        })
        .await;
}

#[tokio::test]
async fn the_largest_saving_is_chosen_and_others_join_when_they_combine() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let tenth = Discount::create()
                .title("Tenth")
                .method(DiscountMethod::Code)
                .kind(DiscountKind::PercentOff)
                .class(DiscountClass::Product)
                .percent_off(10)
                .combines_with_order(true)
                .await
                .unwrap();
            code(&tenth, "TENTH").await;
            let ten = Discount::create()
                .title("Ten off")
                .method(DiscountMethod::Code)
                .kind(DiscountKind::AmountOff)
                .class(DiscountClass::Order)
                .amount_off(usd("10.00"))
                .combines_with_product(true)
                .await
                .unwrap();
            code(&ten, "TEN").await;
            let pricing = Discount::price(basket().code("ten").code("tenth"))
                .await
                .unwrap();
            assert_eq!(
                (codes(&pricing), pricing.total),
                (vec![Some("TENTH"), Some("TEN")], usd("61.10")),
                "$10 saves more, but products go first: 10% of $78.99, then $10 of $71.10"
            );

            let fifth = percent("Fifth", DiscountClass::Order, 20).await;
            code(&fifth, "FIFTH").await;
            let pricing = Discount::price(basket().code("tenth").code("fifth"))
                .await
                .unwrap();
            assert_eq!(codes(&pricing), [Some("FIFTH")]);
            assert_eq!(
                (
                    pricing.rejected[0].code.as_str(),
                    &pricing.rejected[0].error
                ),
                (
                    "tenth",
                    &Error::DoesntCombine {
                        code: "TENTH".into(),
                        with: "FIFTH".into()
                    }
                )
            );

            let ship = Discount::create()
                .title("Free shipping")
                .method(DiscountMethod::Code)
                .kind(DiscountKind::FreeShipping)
                .class(DiscountClass::Shipping)
                .combines_with_order(true)
                .await
                .unwrap();
            code(&ship, "SHIP").await;
            let failed = Discount::apply("ship", basket().code("fifth"))
                .await
                .unwrap_err();
            assert_eq!(
                error(&failed),
                Error::DoesntCombine {
                    code: "SHIP".into(),
                    with: "FIFTH".into()
                },
                "a percent that doesn't combine with shipping keeps it out"
            );
            db::table("discounts")
                .filter(col("id").eq(fifth.id))
                .update(values! { combines_with_shipping: true })
                .await
                .unwrap();
            let pricing = Discount::apply("ship", basket().code("fifth"))
                .await
                .unwrap();
            assert!(pricing.free_shipping);
            assert_eq!(codes(&pricing), [Some("FIFTH"), Some("SHIP")]);
        })
        .await;
}

#[tokio::test]
async fn apply_names_the_codes_the_new_one_pushed_out() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let summer = percent("Summer", DiscountClass::Order, 10).await;
            code(&summer, "SUMMER10").await;
            let ten = amount("Ten off", DiscountClass::Order, "10.00").await;
            code(&ten, "TENOFF").await;
            let cart = || basket().code("summer10").code("nope");
            assert!(
                Discount::price(cart())
                    .await
                    .unwrap()
                    .displaced()
                    .is_empty()
            );

            let pricing = Discount::apply("tenoff", cart()).await.unwrap();
            assert_eq!(codes(&pricing), [Some("TENOFF")]);
            assert_eq!(
                pricing.displaced(),
                ["SUMMER10"],
                "$10 saves more than 10% of $78.99, and NOPE never applied"
            );
            assert_eq!(
                serde_json::to_value(&pricing).unwrap()["displaced"],
                serde_json::json!(["SUMMER10"])
            );
            assert!(pricing.rejected.iter().any(|r| r.error
                == Error::DoesntCombine {
                    code: "SUMMER10".into(),
                    with: "TENOFF".into()
                }));

            let again = Discount::apply("TenOff", cart().code("tenoff"))
                .await
                .unwrap();
            assert!(again.displaced().is_empty(), "the basket had it");
        })
        .await;
}

#[tokio::test]
async fn the_saving_is_measured_on_the_basket_alone() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            Discount::code("TENOFF")
                .amount(usd("10.00"))
                .min_subtotal(usd("50.00"))
                .combines_with(DiscountClass::Product)
                .await
                .unwrap();
            Discount::code("WINTER20")
                .percent(20)
                .combines_with(DiscountClass::Product)
                .await
                .unwrap();
            Discount::automatic("Socks on us")
                .buy(2, [Item::tag("shirt")])
                .get(1, [Item::tag("socks")])
                .combines_with(DiscountClass::Order)
                .await
                .unwrap();
            let basket = testing::basket([
                ("TEE", 2, "25.00", ["shirt"]),
                ("SOCKS", 1, "6.00", ["socks"]),
            ]);
            let pricing = Discount::price(basket.code("tenoff").code("winter20"))
                .await
                .unwrap();
            assert_eq!(
                (codes(&pricing), pricing.total),
                (vec![None, Some("WINTER20")], usd("40.00")),
                "20% of $56 saves more than $10, though each takes $10 of the $50 the socks leave"
            );
            assert_eq!(
                pricing.rejected[0].error,
                Error::DoesntCombine {
                    code: "TENOFF".into(),
                    with: "WINTER20".into()
                }
            );
        })
        .await;
}

#[tokio::test]
async fn codes_match_without_case_and_count_once() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let summer = percent("Summer", DiscountClass::Order, 10).await;
            code(&summer, "SUMMER10").await;
            let pricing = Discount::price(basket().code("summer10").code(" SUMMER10"))
                .await
                .unwrap();
            assert_eq!(codes(&pricing), [Some("SUMMER10")]);
            assert_eq!((pricing.discount, pricing.rejected.len()), (usd("7.89"), 0));
            assert!(Discount::apply("Summer10", &basket()).await.is_ok());
        })
        .await;
}

#[tokio::test]
async fn pricing_races_the_limit_on_three_servers() {
    let cluster = cluster(3).await;
    let summer = cluster
        .on(0, async || {
            let summer = percent("Summer", DiscountClass::Order, 10).await;
            code(&summer, "SUMMER10").await;
            db::table("discounts")
                .filter(col("id").eq(summer.id))
                .update(values! { max_uses: 12 })
                .await
                .unwrap();
            summer
        })
        .await;
    let id = summer.id;
    let results = cluster
        .race(24, move |i| {
            Box::pin(async move {
                if i % 2 == 1 {
                    db::table("discounts")
                        .filter(col("id").eq(id))
                        .update(values! { uses: 12 })
                        .await
                        .unwrap();
                }
                Discount::apply("summer10", basket()).await
            })
        })
        .await;
    for result in results {
        match result {
            Ok(pricing) => assert_eq!(pricing.discount, usd("7.89"), "all of it, or none"),
            Err(error) => assert!(error.is_used_up(), "{error}"),
        }
    }
    cluster
        .on(1, async || {
            let failed = Discount::apply("summer10", basket()).await.unwrap_err();
            assert!(failed.is_used_up(), "the last of the 12 uses is taken");
        })
        .await;
}

#[cfg(feature = "organization")]
#[tokio::test]
async fn another_organizations_code_isnt_found() {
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
            let summer = percent("Summer", DiscountClass::Order, 10).await;
            code(&summer, "SUMMER10").await;
            assert!(Discount::apply("summer10", basket()).await.is_ok());

            Organization::forget_current();
            let failed = Discount::apply("summer10", basket()).await.unwrap_err();
            assert_eq!(
                error(&failed),
                Error::CodeNotFound {
                    code: "SUMMER10".into()
                }
            );
        })
        .await;
}
