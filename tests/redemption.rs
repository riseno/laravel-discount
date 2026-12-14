//! Redemption through the public API: the sweep, its command and schedule, and an order with
//! nothing to commit or release. Reserving needs a pricing, which only step 3's `Discount::price`
//! makes, so the reserve, commit, release and race tests live in `src/redemption/tests.rs`.

mod common;

use common::{cluster, order};
use laravel::testing::prelude::*;
use laravel_discount::prelude::*;
use laravel_discount::testing;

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
            testing::expire(&order).await;
            testing::assert_redeemed(&order, &[]).await;
            assert_eq!(Discount::sweep().await.unwrap(), 0);
        })
        .await;
}

#[test]
fn a_test_basket_is_in_usd() {
    let basket = testing::basket([("TSHIRT", 2, "19.00"), ("MUG", 1, "12.00")]);
    assert_eq!(basket.currency, Currency::of("USD").unwrap());
    assert_eq!(basket.lines.len(), 2);
    assert_eq!(
        (basket.lines[0].quantity, basket.lines[0].unit),
        (2, common::usd("19.00"))
    );
}
