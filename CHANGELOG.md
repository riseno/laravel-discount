# Changelog

## 0.4.0

Released on 2026-12-27.

Laravel Rust 0.7.0 support. 0.3 is for Laravel Rust 0.5.

- Builds on `laravel-rust =0.7.0`, `laravel-currency` 0.4 and, with the `organization` feature,
  `laravel-organization` 0.6. Forced changes: none; the public API is the same as 0.3.0.

## 0.3.0

Released on 2026-12-23.

Laravel Rust 0.5.0 support. 0.2 is for Laravel Rust 0.4.

- Builds on `laravel-rust =0.5.0`, `laravel-currency` 0.3 and, with the `organization` feature,
  `laravel-organization` 0.5. Forced changes: none; the public API is the same as 0.2.1.
- Laravel Rust 0.5 runs a write outside a transaction again after a dropped connection. The
  outbox's lease claim (`attempts + 1`) is the only such write that isn't a plain set: a repeat
  finds the lease taken and skips the row until the lease runs out, so an event publishes up to a
  minute later and `attempts` counts at most one extra. Every redemption, use count and code write
  runs in a transaction, and the `insert_or_ignore` calls are repeat-safe.

## 0.2.1

Released on 2026-12-20.

- `commit_discounts` returns `Err(ReservationExpired)` for a reservation the sweep has expired,
  as it already did before the sweep. It returned `Ok(vec![])`, so a payment handler that only
  checked for an error charged the discounted price with no use counted, while the sweep gave the
  use to another order. It's refused on every retry until the order is priced and reserved again.
- Reserving again lets go of an expired reservation the pricing no longer has: its status becomes
  `Released`. Its use came back when it expired, so nothing more comes back and no event is
  recorded.
- `testing::end(&discount)` and `testing::start(&discount)` set `ends_at` or `starts_at` a second
  ago by the database's clock, which `app.travel(..)` doesn't move.

### Upgrading

A handler that took an empty result from `commit_discounts` as "the reservation ran out" (such as
`redeemed.is_empty() && order.discount.is_positive()`) can drop that check and handle
`Err(error) if error.is_reservation_expired()`: price the basket and reserve again, then commit.
`Ok(vec![])` now means the order has nothing reserved, or released it. A handler that only checked
for an error now refuses the late payment, as it should.

## 0.2.0

2026-12-20

Laravel Rust 0.4.0 support. 0.1 is for Laravel Rust 0.3.

- Builds on `laravel-rust =0.4.0`, `laravel-currency` 0.2 and, with the `organization` feature,
  `laravel-organization` 0.3. Forced changes: none; the public API is the same as 0.1.
- Values are checked before each `insert_or_ignore`, which on MySQL cuts a string past its column
  and then skips it as a duplicate, and on SQLite skips a row that breaks a constraint without an
  error (a Laravel Rust 0.4.0 bug):
  - `Inbox::once` refuses a `consumer` over 128 characters or an `event_id` over 26 with
    `Error::Invalid`, where MySQL would have cut it and skipped the work as a repeat;
  - `reserve_discounts` refuses a pricing whose customer is over 255 characters, as
    `Discount::price` already does for a basket;
  - bulk codes refuse a made code that is blank, over 64 characters or not A-Z, 0-9, `-` and `_`.
- The package has no remember-me login or `RequestGuard`.

## 0.1.0

2026-12-14

- Discounts: codes, automatic discounts and bulk codes, taking an amount, a percent, free shipping
  or buy X get Y off, on items by id or tag, with a minimum, a window, and limits in all and per
  customer. A discount can be disabled and enabled.
- Pricing to the cent: `Discount::price` and `Discount::apply` give each line's price, the best
  single code with the automatic discounts that combine with it, and each refused code with its reason.
- Redemption: `reserve_discounts`, `commit_discounts` and `release_discounts` on an order, a
  `discount:sweep` command for reservations that ran out, and `DiscountRedeemed` and
  `DiscountReleased` events through an outbox.
- Safe across servers: limits never overshoot on SQLite, PostgreSQL or MySQL.
- Testing helpers, and the `organization` feature for discounts per organization.
- Not in this version: gift cards, store credit, a price per currency, a cap on a percent, an
  amount off each item, the cheapest-item rule, customer segments and shipping rates other than free.
