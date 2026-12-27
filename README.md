# laravel-discount

Discount codes, automatic discounts and their redemption for
[Laravel Rust](https://github.com/laravel/rust-framework): pricing a basket to the cent, limits that
never overshoot across servers, reservations that expire by the database clock, and redemption
events through an outbox.

## At a glance

```toml
laravel-discount = "0.4"   # features: organization
```

```rust,no_run
# use laravel_discount::prelude::*;
# #[laravel::model::model] pub struct Order { pub id: u64 }
# impl RedeemsDiscounts for Order {}
# async fn example(providers: &mut laravel::foundation::Providers, order: Order) -> laravel::Result<()> {
providers.add(DiscountServiceProvider::new());            // src/app.rs; then `laravel migrate`

Discount::code("SUMMER10").percent(10).max_uses(500).await?;
Discount::code("TENOFF").amount(Money::of("10.00", "USD")?)
    .min_subtotal(Money::of("50.00", "USD")?).once_per_customer().await?;
Discount::automatic("Socks on us").buy(2, [Item::tag("shirt")]).get(1, [Item::tag("socks")]).await?;
Discount::bulk("Influencers", 500).prefix("INF-").percent(15).await?;   // 500 single-use codes

let basket = Basket::new(Currency::of("USD")?)
    .line(Line::new("TSHIRT-S", 3, Money::of("19.00", "USD")?).tags(["shirt"]))
    .customer(42).code("summer10");                       // $57.00, with a code
let pricing = Discount::price(&basket).await?;            // $51.30; a refused code is in .rejected
let pricing = Discount::apply("tenoff", &basket).await?;  // $47.00; Err(MinimumSubtotal) and the like
println!("{} off, {} to pay", pricing.discount, pricing.total);   // SUMMER10 is in .rejected

order.reserve_discounts(&pricing).await?;                 // 15 minutes; Err(UsedUp) when none are left
order.commit_discounts().await?;                          // paid; Err(ReservationExpired) when too late
order.release_discounts().await?;                         // cancelled or refunded: the uses come back
# Ok(()) }
```

Every type, method, error, event, setting and table is in the [reference](docs/api.md).

## Contents

- [Install](#install)
- [Make a discount code](#make-a-discount-code)
- [Automatic discounts, and buy X get Y](#automatic-discounts-and-buy-x-get-y)
- [Codes in bulk](#codes-in-bulk)
- [Price a basket](#price-a-basket)
- [Which discounts combine](#which-discounts-combine)
- [Reserve at checkout and commit when paid](#reserve-at-checkout-and-commit-when-paid)
- [Release, and the sweep](#release-and-the-sweep)
- [Redemption events](#redemption-events)
- [Test your app](#test-your-app)
- [Organizations](#organizations)
- [What the package decided](#what-the-package-decided)
- [Limits](#limits)
- [Many servers at once](#many-servers-at-once)
- [Testing the crate](#testing-the-crate)

## Install

```toml
[dependencies]
laravel-discount = "0.4"
# laravel-discount = { version = "0.4", features = ["organization"] }
```

This release is for Laravel Rust 0.7; laravel-discount 0.3 is for Laravel Rust 0.5, 0.2 for Laravel Rust 0.4 and 0.1 for Laravel Rust 0.3.

`Money`, `Currency` and `Rounding` come with the prelude, so there's nothing else to add. An app
that names laravel-currency itself gives it the version laravel-discount uses, `"0.3"`, so there's
one `Money`.

```rust,no_run
# use laravel::Application;
// src/app.rs
Application::configure().with_providers(|providers| {
    providers.add(laravel_discount::DiscountServiceProvider::new());
});
```

```rust,no_run
// src/models/order.rs: the model a redemption belongs to, as Cashier's Billable is
use laravel::model::model;
use laravel_discount::RedeemsDiscounts;

#[model]
pub struct Order {
    pub id: u64,
}

impl RedeemsDiscounts for Order {}
```

Then `laravel migrate`, or `cargo run -- migrate`: the package keeps eight tables, `discounts`,
`discount_codes`, `discount_items`, `discount_redemptions`, `discount_customer_uses`,
`discount_sources`, `discount_outbox` and `discount_inbox`. It needs Laravel Rust 0.5 with a
database (SQLite, PostgreSQL or MySQL), and the scheduler's cron entry, as reservations expire on a
schedule the package registers itself:

```text
* * * * * cd /path/to/your-app && ./your-app schedule:run >> /dev/null 2>&1
```

A redemption belongs to any model with a `u64` or `i64` key that says `impl RedeemsDiscounts`: an
order, a booking, an invoice.

## Make a discount code

```rust,no_run
# use laravel_discount::prelude::*;
# async fn example() -> laravel::Result<()> {
let summer = Discount::code("SUMMER10")
    .percent(10)                                          // or "12.5": over 0, up to 100
    .starts_at("2027-06-01T00:00:00Z".parse()?)           // by the database's clock
    .ends_at("2027-09-01T00:00:00Z".parse()?)
    .max_uses(500)                                        // in all: reserved and committed count
    .await?;

let tenoff = Discount::code("TENOFF")
    .amount(Money::of("10.00", "USD")?)                   // once per order, across its lines
    .min_subtotal(Money::of("50.00", "USD")?)
    .once_per_customer()                                  // .max_uses_per_customer(1)
    .title("$10 off $50")                                 // the code, unless this says
    .create().await?;                                     // .create(), or await the builder

let found = Discount::find_by_code("summer10").await?;    // Option<Discount>, without case
# Ok(()) }
```

- Exactly one of `.amount`, `.percent`, `.free_shipping` and `.buy(..).get(..)` says what it takes
  off: two, or none, is `Invalid`, naming them. Every argument is checked before anything is
  written, and the refusal says which and what to give instead.
- A code is trimmed and kept upper case, so `summer10` finds `SUMMER10`: 1 to 64 letters, digits,
  `-` and `_`. It's unique in the organization, in any case: `CodeTaken`. Only its case and the
  spaces around it are ignored: `SÚMMER10` isn't `SUMMER10`, whatever the database's collation.
- An amount, and a minimum, is in one currency: a basket in another gets `WrongCurrency`. A percent
  applies in any currency. Make a discount for each currency an amount is in.
- The window is from when it's made, and never ending, unless `.starts_at(..)` and `.ends_at(..)`
  say. Before its `starts_at` a code is refused as one that doesn't exist, `CodeNotFound`, so a
  guess can't find next week's. Limits are 1 to 1,000,000,000, and none unless `.max_uses(..)` or
  `.max_uses_per_customer(..)` says. A limit per customer needs a basket with a customer.
- Change a title, a window or a limit with the model's `update()`. Lowering `max_uses` below
  `uses` refuses no one who has reserved already.
- `discount.disable().await?` switches one off until `discount.enable().await?`, and
  `.disabled()` makes one that starts off. Its codes are refused as `CodeNotFound`, as before it
  starts, and an automatic one stops applying. A reservation made before still commits within its
  time.
- Deleting a discount deletes its codes and redemptions, committed ones too, with no event. To
  stop one, disable it, or end it with `ends_at`.

## Automatic discounts, and buy X get Y

```rust,no_run
# use laravel_discount::prelude::*;
# async fn example() -> laravel::Result<()> {
Discount::automatic("Summer sale")
    .percent(20)
    .on([Item::tag("summer"), Item::id("HAT-1")])         // only these lines; default every line
    .min_quantity(2)                                      // units of those lines
    .await?;

Discount::automatic("Socks on us")
    .buy(2, [Item::tag("shirt")])
    .get(1, [Item::tag("socks")])                         // free; .percent(50) for half price
    .await?;
# Ok(()) }
```

- An automatic discount needs no code: it applies to every basket it holds for, and one that
  doesn't hold is left out silently. Its title stands in for a code in its errors.
- `Item::id(..)` matches a line's id, and `Item::tag(..)` one of its tags, exactly and with case:
  they're the app's strings, and nothing here knows what a product is.
- `min_subtotal` and `min_quantity` count the lines a discount applies to, before any discount;
  for buy X get Y, the bought ones.
- Buy X get Y: each set takes the dearest `buy` units of the items bought, then the cheapest
  `get` units left of the items given, and it repeats while the basket has enough. A unit counts
  once, so buy 1 get 1 on the same items gives the cheaper of each pair.

## Codes in bulk

```rust,no_run
# use laravel_discount::prelude::*;
# async fn example() -> laravel::Result<()> {
let influencers = Discount::bulk("Influencers", 500)      // 500 codes, one use each
    .prefix("INF-")                                       // INF-7KQ2M9XA4R, ...
    .percent(15)
    .once_per_customer()                                  // so no one uses two
    .await?;
let codes = influencers.codes().get().await?;             // Vec<DiscountCode>, to hand out
# Ok(()) }
```

- 1 to 10,000 codes a call, made at random from `23456789ABCDEFGHJKMNPQRSTUVWXYZ` (no `0`/`O` or
  `1`/`I`/`L`) and unique in the organization. Codes that collide are made again, up to five
  times, before it gives up with `CodeTaken` and writes nothing.
- `.length(n)` is the characters after the prefix: 8 to 32, 10 unless it says (about 50 bits, so
  finding one of 10,000 takes about 80 billion guesses), and the prefix and length at most 64.
  Only a bulk discount takes a prefix and a length.
- Each code has one use, and `.max_uses(..)` limits them all together.

## Price a basket

```rust,no_run
# use laravel_discount::prelude::*;
# async fn example(user_id: u64) -> laravel::Result<()> {
let basket = Basket::new(Currency::of("USD")?)
    .line(Line::new("TSHIRT-S-RED", 2, Money::of("19.00", "USD")?).tags(["shirt", "summer"]))
    .line(Line::new("SOCKS", 1, Money::of("6.00", "USD")?).tags(["socks"]))
    .customer(user_id)                                    // for limits per customer
    .code("summer10");                                    // repeatable: every code the cart holds

let pricing = Discount::price(&basket).await?;            // never Err over a code
println!("{} - {} = {}", pricing.subtotal, pricing.discount, pricing.total);   // exact
for line in &pricing.lines { /* line.total, and line.discounts: what each took off it */ }
for applied in &pricing.applied { /* applied.title, applied.code, applied.amount */ }
for rejected in &pricing.rejected {
    println!("{}", rejected.error.message());             // "SUMMER10 has ended."
}

match Discount::apply("tenoff", &basket).await {          // the code the customer just typed
    Ok(pricing) => { /* show pricing.total, and pricing.displaced(): "SUMMER10 removed" */ }
    Err(error) if error.is_minimum_subtotal() => { /* "Spend $50.00 or more to use TENOFF." */ }
    Err(error) => return Err(error),
}
# Ok(()) }
```

- `price` takes the basket's organization's automatic discounts and every code on the basket. A
  code the basket can't have goes in `pricing.rejected`, with an `Error` whose `message()` a
  customer can read; `apply` adds one code and returns its refusal instead. `pricing.free_shipping`
  says the cart charges no shipping.
- When the code `apply` adds keeps out one the basket had, it's `Ok`: the earlier one is in
  `rejected` as `DoesntCombine`, and `pricing.displaced()` names it, so the cart can say "TENOFF
  applied, SUMMER10 removed".
- Every amount is whole minor units. A discount is split across its lines in proportion to what
  each still costs, largest remainder first, so the lines add up to the discount and the discounts
  to `pricing.discount`, and no line goes below zero. A percent is taken once, of its lines'
  total, and rounded down.
- A basket it can't price is `Invalid`: a quantity outside 1 to 1,000,000,000, a line in another
  currency than the basket's, a unit price below zero, or a customer over 255 characters.
  `Line::new` takes the quantity as any integer type, such as a cart's `u32`.
- The customer is who limits per customer count: give an id that stays theirs and is no one
  else's, such as `user.id`, not an email they can change. On MySQL the collation makes ids that
  differ only in case or accents one customer.
- `apply` and `rejected` say whether a code exists, so throttle the route a customer types codes
  into: `.middleware(Throttle::per_minute(10))`, with `laravel::http::middleware::Throttle`.
- A refusal's `message()` names the code as the customer typed it, upper case: escape it when you
  put it in HTML.
- Pricing reads and never writes, so its limits are a hint: reserving is what claims a use.
- `price` and `apply` take `impl Into<Basket>`: a cart package writes `impl From<&Cart> for Basket`
  and calls `Discount::price(&cart)`.

## Which discounts combine

```rust,no_run
# use laravel_discount::prelude::*;
# async fn example() -> laravel::Result<()> {
// Each names the other's class, so they stack
Discount::automatic("Summer sale").percent(20).on([Item::tag("summer")])   // a Product discount
    .combines_with(DiscountClass::Shipping).await?;
Discount::code("SHIPFREE").free_shipping()                                  // a Shipping discount
    .combines_with(DiscountClass::Product).combines_with(DiscountClass::Order).await?;
# Ok(()) }
```

- The class comes from the kind: an amount or a percent with `.on(..)`, and buy X get Y, are
  `Product`; one without `.on(..)` is `Order`; free shipping is `Shipping`. Two discounts stack
  when each names the other's class, and a discount combines with nothing unless it says.
- Every discount that holds is a candidate, and they're taken largest saving first (a tie goes to
  the automatic one, then the older). The saving is what it takes off the basket alone, at full
  price, before any other discount: with the socks free on two $25 shirts and $6 socks, 20% off
  ($11.20 of $56) comes before $10 off, though each would take $10 of the $50 left. Each joins only
  if it combines with every one taken before it; a code left out is `DoesntCombine { with }`, naming
  the one in its way. Free shipping saves 0 here, so it comes last: give it `.combines_with(..)` to
  stack it.
- `Product` discounts are taken off first, then `Order`, then `Shipping`, so a later percent is of
  what the earlier ones left.
- A code that holds but takes nothing off is `NothingOff`, such as buy X get Y without a full set;
  an automatic one is left out.

## Reserve at checkout and commit when paid

```rust,no_run
# use laravel_discount::prelude::*;
# #[laravel::model::model] pub struct Order { pub id: u64 }
# impl RedeemsDiscounts for Order {}
# async fn example(order: Order, basket: Basket) -> laravel::Result<()> {
let pricing = Discount::price(&basket).await?;            // on the server, at checkout
let redemptions = order.reserve_discounts(&pricing)
    .expires_in(30.minutes())                             // 15 unless it says
    .await?;                                              // Err(UsedUp), Err(AlreadyUsed): none kept

// Paid: every reservation is kept for good, or none
match order.commit_discounts().await {
    Ok(redeemed) => println!("{} discounts redeemed", redeemed.len()),
    Err(error) if error.is_reservation_expired() => { /* price and reserve again, then commit */ }
    Err(error) => return Err(error),
}
# let _ = redemptions;
# Ok(()) }
```

- A use is taken when it's reserved: `discount.uses` counts the `Reserved` and `Committed`
  redemptions, so two checkouts can't both take the last one. Any refusal rolls the whole
  reservation back.
- **The order is the idempotency key**: it has at most one live redemption of each discount.
  Reserving again *sets* what the order has: the same discount, code and customer keep their use
  and start the time again, one the pricing no longer has is released, even one that expired, and
  a new one is claimed. A retry never counts twice.
- Reserve trusts the `Pricing` it's given for the amounts and the basket's conditions: reserve it
  as `price` returned it on the server, never one a client sent or one changed since. It checks
  again each discount's window and limits, and that each code is its discount's.
- One order's reserves, commits and releases run one at a time, on any server: two checkouts of
  one order with different pricings leave it with the last one's, and the other's
  `Vec<Redemption>` is out of date. Read `order.redemptions()`, or commit, before charging.
- `commit_discounts` refuses a reservation whose time is up, whether or not the sweep has run:
  `ReservationExpired`, and none is committed. It's refused again on every retry until the order
  is priced and reserved again, as the sweep may have given the use to another order. One
  committed already is returned as it is. One reserved before the discount ended commits within
  its time. `Ok(vec![])` is an order with nothing reserved, or released.
- `order.redemptions()` is a query of its `Reserved` and `Committed` redemptions, and
  `redemption.source::<Order>()` reads the order back.

## Release, and the sweep

```rust,no_run
# use laravel_discount::prelude::*;
# #[laravel::model::model] pub struct Order { pub id: u64 }
# impl RedeemsDiscounts for Order {}
# async fn example(order: Order) -> laravel::Result<()> {
let released = order.release_discounts().await?;          // cancelled or refunded; none is Ok(vec![])
let expired = Discount::sweep().await?;                   // what `discount:sweep` runs: how many
# let _ = (released, expired);
# Ok(()) }
```

- A release ends the order's `Reserved` and `Committed` redemptions, and gives each use back
  exactly once: the discount's, the code's and the customer's. So a refunded customer can use a
  once-per-customer code again.
- `discount:sweep` is scheduled every minute, on every server at once: each reservation past its
  time expires once, whichever server gets there first. Run it by hand with
  `cargo run -- discount:sweep`, which prints `Expired 3 reservations.` on stderr, as the
  framework's status lines go.
- Times are the database's: `expires_at`, `starts_at` and `ends_at` are compared with the database
  clock, so servers whose clocks disagree still agree.

## Redemption events

```rust,no_run
use laravel::event::listener;
use laravel_discount::{DiscountRedeemed, Inbox};

#[listener(queued)]
async fn thank(redeemed: laravel::event::Event<DiscountRedeemed>) -> laravel::Result<()> {
    Inbox::once("thank", &redeemed.id, async || {
        // Email redeemed.customer about redeemed.code...
        Ok(())
    })
    .await?;
    Ok(())
}
```

`DiscountRedeemed { id, redemption_id, discount_id, code, customer, source_type, source_id, amount }`
is recorded by a commit. `DiscountReleased` has the same fields, with `reason` (`Released` or
`Expired`) and `redeemed` (whether it was committed first), and is recorded by a release and the
sweep.

- Each event is written to an outbox in the transaction that made the change, so a rolled-back
  change records none, and published after it by a one-second tick on every server.
- Delivery is **at least once**: a crash before the mark publishes again. A listener that mustn't
  run twice wraps its work in `Inbox::once(consumer, event.id, ..)`, as above.

## Test your app

```rust,no_run
# use laravel_discount::prelude::*;
# #[laravel::model::model] pub struct Order { pub id: u64 }
# impl RedeemsDiscounts for Order {}
use laravel::testing::prelude::*;
use laravel_discount::testing;

# async fn example(app: Application, order: Order) -> laravel::Result<()> {
let summer = Discount::code("SUMMER10").percent(10).await?;
let basket = testing::basket([("TEE", 2, "25.00", ["shirt"]), ("SOCKS", 1, "6.00", ["socks"])])
    .code("summer10");                                    // USD; tags are optional
order.reserve_discounts(&Discount::price(basket).await?).await?;
testing::assert_uses(&summer, 1).await;
testing::expire(&order).await;                            // its time is up now
app.command("discount:sweep").await.assert_error_output_contains("Expired 1 reservations.");
testing::assert_uses(&summer, 0).await;
testing::end(&summer).await;                              // ends_at a second ago
assert!(Discount::apply("summer10", testing::basket([("TEE", 1, "25.00")])).await.is_err());
# Ok(()) }
```

They read the database, so they hold under `laravel::event::fake()` too, and panic with what they
found (`discount 3 ("SUMMER10") has 2 uses, not 1`). `testing::assert_redeemed(&order,
&["SUMMER10"])` checks the codes an order committed, in any case.

- `testing::basket` takes lines of one shape: `(id, quantity, price)`, or `(id, quantity, price,
  tags)` with `vec![..]` when their numbers of tags differ.
- `discount:sweep` prints on stderr, so check it with `assert_error_output_contains`;
  `Discount::sweep()` returns how many.
- Windows go by the database's clock, which `app.travel(..)` doesn't move: `testing::end(&discount)`
  ends one now and `testing::start(&discount)` starts one now.

An event is published after the change commits, so publish it before checking, and feed a copy of
it to the listener to check a second delivery does nothing:

```rust,no_run
# use laravel_discount::prelude::*;
# use laravel_discount::Inbox;
# #[laravel::model::model] pub struct Order { pub id: u64 }
# impl RedeemsDiscounts for Order {}
# #[laravel::event::listener(queued)]
# async fn thank(redeemed: laravel::event::Event<DiscountRedeemed>) -> laravel::Result<()> {
#     Inbox::once("thank", &redeemed.id, async || Ok(())).await?;
#     Ok(())
# }
use laravel::event;
use laravel::testing::prelude::*;
use laravel_discount::{DiscountRedeemed, Outbox};

# async fn example(app: Application, order: Order) -> laravel::Result<()> {
let events = event::fake();
order.commit_discounts().await?;                          // or post to the app's pay route
assert_eq!(Outbox::publish().await?, 1);                  // what the tick does within a second
events.assert_dispatched_where::<DiscountRedeemed>(|redeemed| {
    redeemed.code.as_deref() == Some("SUMMER10")
});

let redeemed = (*events.dispatched::<DiscountRedeemed>()[0]).clone();
app.listener(thank, redeemed.clone()).await?;
app.listener(thank, redeemed).await?;                     // delivered again: the inbox skips it
app.assert_database_count("discount_inbox", 1).await;
# Ok(()) }
```

## Organizations

With the `organization` feature, each laravel-organization organization has discounts and codes of
its own.

```rust,no_run
# #[cfg(feature = "organization")]
# mod example {
# use laravel_discount::prelude::*;
use laravel_organization::Organization;

# async fn example(shop: Organization, basket: Basket) -> laravel::Result<()> {
// In a request IdentifyOrganization resolved: the current organization's code
Discount::code("SUMMER10").percent(10).await?;

// A guest in the shop's storefront, with no organization current
let pricing = Discount::price(basket.in_organization(&shop)).await?;
# Ok(()) }
# }
```

- Discounts and codes get the current organization's id when they're made; outside any
  organization it's 0, as without the feature, so turning it on needs no migration.
- A code is unique in its organization, and pricing looks only at the basket's: the current one,
  or the one `in_organization` names. `Discount::find_by_code` looks in the current one.
- Reserving another organization's discount while one is current is `NotInOrganization`.
  `Discount::scoped()`, `Scoped<Discount>` and `Discount::without_organization_scope()` are
  laravel-organization's.
- A queued job runs in no organization unless its `middleware()` is laravel-organization's
  `InOrganization`.

## What the package decided

These are the defaults the package chose. Most can be set; none is a promise you can't change.

- **A reservation lasts 15 minutes** unless `.expires_in(..)` says, or `DISCOUNT_RESERVE_MINUTES`.
  Under a minute or over 30 days fails at boot.
- **A use is taken at checkout**, when it's reserved, not at payment: an abandoned checkout gives
  it back at the sweep.
- **Nothing stacks unless both discounts say so**, so a basket gets its best single code, plus
  the automatic discounts that combine with it: largest saving first.
- **A percent rounds down** to the minor unit, so a customer never gets more than it says.
- **An amount off is once per order**, in one currency, split across the lines it applies to.
- **`.get(n, ..)` is free** unless `.percent(..)` says how much.
- **Codes don't care about case**, and are unique in the organization. Bulk codes are single use,
  with no characters that look alike.
- **`price` lists a refused code, and `apply` refuses it.** A code that takes nothing off is
  refused (`NothingOff`); an automatic discount that takes nothing off is left out.
- **Refusals answer HTTP 422** (the basket can't have the code), **409** (a limit or a combination)
  **or 404** (another organization's), and a wrong setting 500. A JSON request gets
  `{"message", "error", ..}`, with the plain `message` for a customer; see
  [Errors](docs/api.md#errors).

## Limits

- Gift cards, store credit, a price per currency for one amount off, a cap on a percent, an amount
  off each item, the cheapest-item rule, customer segments and discounts on shipping rates other
  than free aren't in this version.
- **Choosing is greedy.** Largest saving first can miss two smaller discounts that save more
  together than the largest alone. A chosen discount that the ones before it left nothing to take
  is dropped, but a code it already kept out stays `DoesntCombine`.
- **Pricing doesn't hold a use.** Between `price` and `reserve_discounts` another checkout can take
  the last one, and the reserve says `UsedUp`.
- **An order's row stays.** `discount_sources` keeps a row for each order that ever reserved, so
  its reserves, commits and releases take it in turn.
- **A mass update skips the counts.** `Discount::query().update(..)` and `db::table(..)` on `uses`
  or `discount_redemptions` change them without the conditional updates, and without an event.
  Change them only through reserve, commit, release and the sweep.

## Many servers at once

```rust,no_run
# use laravel_discount::prelude::*;
# #[laravel::model::model] pub struct Order { pub id: u64 }
# impl RedeemsDiscounts for Order {}
# async fn example(pricing: Pricing, one: Order, two: Order) -> laravel::Result<()> {
// SUMMER10 has one use left, and two servers reserve it at once: one does, the other gets UsedUp
let (first, second) = tokio::join!(
    one.reserve_discounts(&pricing),
    two.reserve_discounts(&pricing),
);
# Ok(()) }
```

- A use is claimed with one conditional update, `uses = uses + 1 WHERE max_uses IS NULL OR uses <
  max_uses`, in the discount's window by the database clock; then the code's, then the
  customer's. A CHECK keeps each count from going below zero.
- A reserve, commit or release takes the order's `discount_sources` row first, then its
  discounts' rows in id order; the sweep takes only the discounts'. So calls on one order or one
  discount queue rather than deadlock, and a transaction is tried again on a deadlock.
- A redemption ends once: a conditional update of its status, so a release, a commit and the sweep
  racing on one have one winner, and its uses come back once.
- `tests/distributed.rs` runs three servers on one database, on SQLite, PostgreSQL and MySQL. A
  basket with two codes is priced on one; its orders race across all three for the codes' last
  uses, and are committed, released, or left to expire and swept while others reserve. Throughout,
  each discount's uses equal its live redemptions and never pass its `max_uses`.

## Testing the crate

`cargo test --all-features --features laravel/database-sqlite` runs everything on SQLite.
[docs/api.md](docs/api.md#testing-the-crate) says how to run it on PostgreSQL and MySQL, as CI
does.

## License

MIT.
